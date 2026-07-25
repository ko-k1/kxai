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

**A2A (Agent-to-Agent)** — Direct MCP communication between peer nodes at the same rank level. Sibling agents can call each other's MCP tools directly without going through a parent.

**Action** — A concrete operation produced by an agent (modify file, create file, delete file, send message). The basic unit of agent output.

**Actor** — A computational entity with private state, a mailbox for message receipt, and asynchronous message-driven execution. The agent model is built on actors.

**ADR (Architecture Decision Record)** — A document capturing an architectural decision, its context, rationale, and consequences. Stored in `docs/adr/`.

**Agent** — A stateful, event-driven actor with scoped capabilities. An agent is NOT an LLM — it is a runtime entity that may use an LLM as its inference engine.

**Agent Explosion** — A failure mode where the coordinator spawns too many agents simultaneously, overwhelming system resources.

**Agent Hierarchy** — *(Design / partially implemented)* Planned 3-tier structure: Root Coordinator → Domain Lead → Worker. Current architecture has no domain leads; `CoordinatorAgent` decomposes multi-file code tasks and `CodeWorkerAgent` executes one-writable-file child tasks.

**Agent Runtime** — The core runtime component that manages agent lifecycle (spawn, execute, suspend, destroy).

**Application Layer** — The `kxai-application` crate, which composes agents,
provider backends, repositories, clients, and interactive tool catalogs. It is
the permitted convergence point for lower-layer dependencies and contains no
transport controller or UI rendering.

**Append-Only Log** — The event store where all system events are recorded in order. Enables replay, rollback, and audit.

## B

**Brain** — *(Legacy term)* The original trait that abstracted model invocation. Superseded by the core-owned **SamplingBackend**. Infrastructure adapters include OpenAI-compatible, Anthropic, Gemini, and deterministic offline operation.

**Budget** — Resource limits assigned per task: token budget, time budget, retry budget.

## C

**Capability** — A permission granted to an agent, defined as a resource pattern + allowed actions.

**CapabilityGrant** — A signed token issued by a parent node to its child at spawn time, listing the child's permitted tools and constraints. Presented with every MCP tool call for permission verification.

**Capability Security** — The security model where agents have explicit, scoped permissions enforced at every operation.

**CCR (Compress-Cache-Retrieve)** — *(Helper / planned retrieval surface)* A compaction pattern where original payloads are stored by BLAKE3-derived hash and compacted text can reference them with `<<ccr:HASH>>` markers. Current helper stores are in-memory, file-backed, and no-op; the `/compact` slash command archives removed messages separately and does not expose CCR retrieval.

**Change Proposal** — A packaged set of file changes produced by a worker, submitted for validation and merge.

**Chat Compaction** — The implemented TUI `/compact` operation for chat history. It deterministically keeps the last 5 messages, prepends a local summary of earlier messages, archives removed messages under `.kxai/session/{uuid}/compactions/{ts}-raw.jsonl`, and resets session token usage without calling an LLM.

**ChatConfig** — *(See ConversationalAgent)* Configuration for the conversational agent: `allow_destructive`, `max_turns`, `max_turn_continuations`, `max_tokens`, and `system_prompt`. `max_turns` is the per-chunk model-turn limit; `max_turn_continuations` controls how many automatic chunks may follow. The final `Reached maximum turn limit.` message is emitted only after the total guard is exhausted.

**ChatEvent** — A typed event emitted by the conversational agent during a conversation turn. Variants: `Token`, `ToolCallMade`, `ToolSuccess`, `ToolError`, `ConfirmRequest`, `Done`. Each UI layer renders these according to its visibility settings.

**Chat Session** — An interactive conversation between a user and the ConversationalAgent. State includes conversation history and undo backups.

**CLI** — Command-line interface for interacting with the system (`kxai task create`, `kxai chat`, `kxai status`, etc.).

**Code Graph** — *(Design / not yet implemented)* The semantic index's graph of code relationships. `kxai-semantic` crate has parser stubs only.

**CodeWorkerAgent** — The concrete `kxai-agents` behavior for a validated
file-scoped code task. It consumes an immutable `WorkerContext`, runs the
shared model/tool loop against a capability-scoped repository, and returns
deterministically ordered file changes. It is intentionally not a
general-purpose knowledge worker.

**Commit** — The act of merging a validated change proposal into the main codebase.

**Complexity Score** — A deterministic score (0.0–1.0) measuring task complexity, used for model routing and priority.

**Consistency Level** — The strength of consistency guarantee for a resource: Strong, Eventual, or Causal.

**Context** — The information passed to an agent/LLM for a task. Composed from memory layers and compressed by the knowledge compression pipeline.

**Context Assembly** — The process of constructing the optimal context for a task from the memory hierarchy.

**Context Pollution** — Degradation of AI response quality caused by irrelevant or outdated information in the context.

**ConfirmRequest** — A ChatEvent variant emitted when the conversational agent wants to perform a destructive operation (`write_file`, `run_command`) and `allow_destructive` is false. The UI pauses and prompts the user to accept or deny.

**ConversationalAgent** — An interactive AI agent that runs a REPL loop with tool-use capability. Users drive kxai through natural language: ask questions, search code, read/write files, run commands, or spawn coding child agents. Emits a `ChatEvent` stream that UI layers render. Uses `SamplingBackend` for LLM inference and a `Tool` registry for tool execution.

**Conversation Turn** — A single user message and the resulting assistant response in a chat session. May involve multiple tool call/result round-trips within one turn.

**Coordinator** — The `kxai-agents` behavior that decomposes a multi-file task into child tasks and observes their outcomes. Validation and commit are separate responsibilities of `TransactionalWorkflowDriver`.

**CRDT (Conflict-Free Replicated Data Type)** — A data structure that allows concurrent edits that mathematically guarantee convergence without coordination.

## D

**DAG (Directed Acyclic Graph)** — The structure of task dependencies. A task DAG must have no cycles.

**Deadlock** — A state where two agents each hold a lock the other needs. Detected via wait-for graph cycle detection.

**Dependency Pruning** — Removing unnecessary dependency files from context to reduce token usage.

**Deterministic Core** — The components of the system that are fully deterministic and testable: scheduler, event bus, validation pipeline, repository, semantic index.

**Domain** — *(Design / not yet implemented)* A logical boundary grouping related code (e.g., "auth", "api", "frontend"). Not enforced in current architecture.

**Domain Lead** — *(Design / not yet implemented)* A long-lived agent that owns domain context. Not implemented.

**Domain Memory** — *(Design / not yet implemented)* The memory layer containing domain-specific knowledge. Not implemented — `MemoryStore` trait exists but has no implementation.

## E

**Escalation** — The process of delegating a tool call from a child node to its parent when the child lacks the required capability. The parent executes the operation on behalf of the child and returns the result.

**Ephemeral Context** — The current LLM context window. Discarded after each inference call.

**Episodic Memory** — Records of past events and outcomes. Used to avoid repeating past mistakes.

**Event** — A typed message on the event bus representing something that happened in the system.

**Event Bus** — The publish/subscribe communication backbone. All agent and system communication goes through it.

**Event Sourcing** — Storing all state changes as an append-only sequence of events. Enables full auditability and replay.

## F

**Failure Mode** — A specific way the system can fail. Each failure mode has defined detection, recovery, and prevention mechanisms.

**Fallback Chain** — The ordered list of models to try when a task fails (e.g., fast → balanced → powerful → human).

## G

**Global Memory** — *(Design / not yet implemented)* The top-level memory layer. Not implemented.

## H

**Human Checkpoint** — A point in the workflow where human approval is required before proceeding.

## I

**Impact Analysis** — *(Design / not yet implemented)* Deterministic analysis of what breaks if a given file/symbol changes. Requires semantic index.

**Isolation** — The principle that workers operate on isolated snapshots and cannot interfere with each other.

## K

**Knowledge Compression** — The process of reducing context to the minimal semantic subset before LLM invocation.

## L

**LLM (Large Language Model)** — The inference engine used by agents for semantic reasoning. Treated as a pluggable component behind the SamplingBackend trait.

**LLM Session Compaction** — *(Helper / not wired to `/compact`)* A compaction helper path where `PipelineOrchestrator::run_session_compaction(..., Some(compact_backend), ...)` can ask a `ChatBackend` to summarize messages via `llm_extract`. Present in code, but not used by the current slash command.

**Lock** — A mechanism to prevent conflicting concurrent modifications. See Semantic Lock.

**Log Store** — The central append-only log service. Every node writes a log entry for each operation. Agents read the Log Store before think() to assemble cluster-state context. Exposes MCP tools: log/append, log/query, log/replay.

## M

**Mailbox** — An agent's message queue. Incoming messages are buffered and processed asynchronously.

**MCP (Model Context Protocol)** — *(Design / not yet implemented in this form)* A protocol layer for AI tools. Current kxai uses a simpler TCP IPC protocol (length-prefixed JSON) for daemon-client communication and a `SamplingBackend` trait for LLM abstraction. MCP integration is planned for the distributed phase.

**Memory Hierarchy** — *(Design / not yet implemented)* Planned 4-layer memory structure. Only `MemoryStore` trait interface exists.

**Memory Pollution** — See Context Pollution.

**Merge** — The process of integrating a validated change proposal into the main codebase.

**Message** — A typed communication unit between agents (TaskRequest, TaskResult, CapabilityRequest, etc.).

**Model Router** — *(Design / not yet implemented)* A planned component for LLM selection. Currently provider choice is a flat CLI/config flag (`--llm-provider`).

**Model Tier** — A category of LLM capability/cost: Fast, Balanced, Powerful, Specialized.

**MVCC (Multi-Version Concurrency Control)** — Database-inspired isolation mechanism where each worker sees a consistent snapshot of the repository.

## N

**Negotiation Protocol** — A future mechanism for resolving disagreements between agents (voting, arbitration, compromise).

**Node** — *(Design / not yet implemented)* A process in the planned distributed kxai cluster. Current architecture is single-process (`kxaid`).

**NodeId** — *(Design / not yet implemented)* A planned identifier for distributed nodes. Not used in current single-process architecture.

## O

**Observability** — The system's ability to expose internal state through tracing, metrics, logging, and reasoning traces.

**Ownership** — The assignment of code resources to specific domains or agents. Only the owner can make mutable changes.

## P

**Parallelism Detection** — The scheduler's ability to identify tasks that can run concurrently without resource conflicts.

**Pending** — Task state: created but dependencies are not yet resolved.

**Priority** — A numeric value (0–255) determining task ordering in the queue.

**Protocol Crate** — The `kxai-protocol` crate. It owns canonical daemon RPC
method identifiers and the bounded length-prefixed JSON frame codec shared by
client and server. It is distinct from the future MCP design documents.

**Prompt Injection** — A security attack where user content in the prompt subverts system instructions.

## Q

**Queue** — The task queue. Tasks wait here until a worker is available.

## R

**Reasoning Log** — The record of an AI's reasoning for a decision. Attached to events in the event sourcing log.

**Repository** — The source control abstraction layer. Provides read/write/snapshot/commit/rollback without exposing git directly.

**Retry** — Task state: a previous attempt failed and the task is being re-executed.

**Root Coordinator** — *(Design / not yet implemented)* A planned top-level coordinator. Not implemented — the daemon's `Runtime` handles task lifecycle directly.

## S

**Sampling** — MCP protocol method (sampling/createMessage) for requesting LLM inference from an LLM-enabled node. The SamplingBackend trait serves these requests. Enables dynamic model routing across the cluster.

**SamplingBackend** — The core-owned provider-neutral trait that abstracts model invocation. `think` returns a typed `Result<Response, LLMError>` and `think_stream` forwards typed deltas. Infrastructure supplies Anthropic, Gemini, OpenAI-compatible, and `OfflineBackend` adapters behind `model::provider`. Supersedes the legacy **Brain** trait; future MCP sampling may adapt to it but is not the current daemon protocol.

**Sandbox** — The isolation mechanism for worker execution (tempdir, worktree, container, microVM).

**Scheduler** — The deterministic component that manages task ordering, resource allocation, and execution planning.

**Semantic Conflict** — A conflict where a change breaks a meaning-level contract (trait, interface, schema) even if no file lines overlap.

**Semantic Index** — *(Design / not yet implemented)* The deterministic code understanding layer. `kxai-semantic` crate has parser struct definitions (tree-sitter stubs) but no working analysis pipeline.

**Semantic Lock** — A lock on a meaning-level resource (trait, interface, schema) rather than a file.

**Semantic Memory** — High-level knowledge about coding style, architecture decisions, and design tradeoffs.

**Smart Compaction** — *(Partial / planned)* The richer compaction pipeline under `apps/tui/src/compaction/` for safety filtering, lossless reformatting, routing, offloading, progressive compression, advanced compression, conservative filtering, and optional CCR markers. It is separate from the currently wired deterministic `/compact` chat command.

**Snapshot** — An isolated, immutable view of the repository at a point in time, given to a worker for exclusive access.

**Spawn** — The act of creating a new agent instance for a task.

**Streamable HTTP** — An MCP transport that uses a single HTTP request with SSE streaming response. Used for peer A2A connections between sibling nodes. Enables bidirectional communication without maintaining two separate connections.

**Structural Memory** — Knowledge of the codebase's physical and logical structure: module graph, symbol table, dependencies.

**Suspension** — A paused agent state that preserves state and snapshot without consuming execution resources.

**SystemError** — The top-level error type encompassing all system errors (Task, Agent, Repository, LLM, etc.).

## T

**Task** — A unit of work in the system. Has a kind, state, priority, dependencies, and budget.

**Task Graph** — The DAG of task dependencies. The scheduler traverses this graph to determine execution order.

**Task Memory** — Task-specific context assembled fresh for each task. Discarded on completion.

**Token Budget** — A limit on the number of LLM tokens a task can consume. Prevents token runaway.

**Tool** — An executable capability registered with the ConversationalAgent. Defined by a `ToolDef` (name, description, JSON Schema for args) and an async `call` method. Current catalogs may include `search_files`, `grep_code`, `read_file`, `write_file`, structured `run_command`, and `run_agent_task`; profile permissions determine which are present.

**ToolCall** — A structured request from the LLM to invoke a tool. Contains `id` (correlation), `name`, and `args` matching the tool's JSON Schema. The `ConversationalAgent` routes `ToolCall`s to the matching `Tool` and returns the `ToolResult` back to the LLM.

**ToolDef** — The definition of a tool exposed to the LLM. Contains `name`, `description`, and `input_schema` (JSON Schema object). Each `SamplingBackend` renders `ToolDef[]` into its native tool format.

**ToolResult** — The output of a tool execution. Either `Text(String)` for success or `Error(String)` for failure. Injected back into the conversation so the LLM can continue reasoning.

**Trace** — A record of a single operation's execution, including timing, tokens, and errors.

**Trait Implementation Graph** — A code graph tracking which types implement which traits. Used for semantic conflict detection.

**tree-sitter** — The parser framework used for deterministic AST parsing and semantic analysis.

## V

**Validation Pipeline** — The multi-stage deterministic check (AST → TypeCheck → Lint → Security → Tests) before any merge.

## W

**WAL (Write-Ahead Log)** — The appendix-only reasoning log, analogous to database WALs. Enables rollback and replay.

**Worker** — The conceptual ephemeral agent role. The implemented concrete
behavior is `CodeWorkerAgent`, which accepts one writable file scope.

**WorkerContext** — The immutable, validated execution context consumed by
`CodeWorkerAgent`; it contains the task, scoped repository, backend, tool
catalog, model context, prompt, budget, clock, and event sink assembled before
execution.

**Working Memory** — The current task's active reasoning state. Ephemeral and task-scoped.
