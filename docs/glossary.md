---
title: Glossary
tags: [reference, terminology, glossary, definitions]
related: []
glossary: [Complete terminology reference across 60+ terms]
priority: required
reading_order: 0
---

# Glossary

Status: **Partial — terms of built and unbuilt designs alike** as of 2026-11-12.
An entry defines a term; it does not say whether the thing is built. Follow
its link: that page's `Status` line and [`dev/gaps.md`](../dev/gaps.md) say
how much exists ([owners](document-manifest.md#one-owner-per-fact)).

## A

**A2A (Agent-to-Agent)** — Direct communication between peer agents without going through a parent: MCP calls between sibling nodes ([MCP architecture](mcp/architecture.md)), and in [adaptive orchestration](core/adaptive-orchestration.md#agent-network) messages between authorized agents, each checked by the system against the recipient's grants.

**Action** — A concrete operation produced by an agent (modify file, create file, delete file, send message). The basic unit of agent output.

**Actor** — A computational entity with private state, a mailbox for message receipt, and asynchronous message-driven execution. The agent model is built on actors.

**Adaptive Orchestration Engine (AOE)** — The system component that chooses each task's execution mode under deterministic policy and compiles its execution plan. See [core/adaptive-orchestration.md](core/adaptive-orchestration.md) and ADR-0013.

**ADR (Architecture Decision Record)** — A document capturing an architectural decision, its context, rationale, and consequences. Stored in `docs/adr/`.

**Agent** — A stateful, event-driven actor with scoped capabilities. An agent is NOT an LLM — it is a runtime entity that may use an LLM as its inference engine.

**Agent Explosion** — A failure mode where the coordinator spawns too many agents simultaneously, overwhelming system resources.

**Agent Hierarchy** — The three-tier structure Root Coordinator → Domain Lead → Worker of the [agent model](agents/agent-model.md#agent-hierarchy). The behaviors that run are described in [worker agent](agents/worker-agent.md).

**Agent Runtime** — The core runtime component that schedules and supervises task-owned agent execution and drives each agent's lifecycle ([execution runtime](core/execution-runtime.md)).

**Application Layer** — The `koteli-application` crate, which composes agents,
provider backends, repositories, clients, and interactive tool catalogs. It is
the permitted convergence point for lower-layer dependencies and contains no
transport controller or UI rendering.

**Append-Only Log** — A durable ordered event store suitable for audit or state reconstruction. The [event journal](core/event-system.md#durable-journal) is an observation record and is not used as one.

**Authority Protocol** — Permission as agent identity × role × task scope × typed capability (`read:`, `write:`, `spawn:`, `approve:`), enforced by the system; see [core/adaptive-orchestration.md](core/adaptive-orchestration.md#authority-protocol).

## B

**Brain** — *(Legacy term)* The original trait that abstracted model invocation. Superseded by the core-owned **SamplingBackend**. Infrastructure adapters include OpenAI-compatible, Anthropic, Gemini, and deterministic offline operation.

**Budget** — Resource limits assigned per task: token budget, time budget, retry budget (`TaskBudget`, [task system](core/task-system.md#budgets)). A profile's `budget-usd` separately caps what a task may cost ([configuration](architecture/configuration.md#agentstoml-and-prompts)).

## C

**Capability** — A permission granted to an agent, defined as a resource pattern + allowed actions.

**CapabilityGrant** — A signed token a parent node issues to a child in the [MCP architecture](mcp/architecture.md). Not the typed grants of the Authority Protocol.

**Capability Security** — The security model where agents have explicit, scoped permissions enforced at every operation.

**Causal Graph** — Typed relations recording why a state or event followed from earlier state, actions, observations, and decisions. See [semantic/causal-graph.md](semantic/causal-graph.md).

**CCR (Compress-Cache-Retrieve)** — A compaction pattern in which original payloads are stored by hash and compacted text refers to them through a retrieval marker. [Chat compaction](architecture/smart-compaction.md#deliberate-absences) leaves it out on purpose.

**Change Proposal** — A packaged set of file changes produced by a worker, submitted for validation and merge.

**Chat Compaction** — The implemented TUI manual/automatic whole-turn
reduction flow. It requests a shrinking summary from the session's model, or
the `compactor` profile's where there is one, falls back to a structured local summary, retains the current and
queued turn, and transactionally writes a versioned archive, message log, and
session index.

**ChatConfig** — Configuration for the conversational agent (`crates/core/src/chat.rs`): `allow_destructive`, `max_turns`, `max_turn_continuations`, `context_window`, `auto_compact`, `auto_compact_threshold`, and `system_prompt`. `max_turns` is the per-chunk model-turn limit; `max_turn_continuations` controls how many automatic chunks may follow. Only after the total guard is exhausted does a chat turn stop, keeping its work, with `Stopped: this turn reached its limit of <n> model turns. What it changed is kept; say "go on" to continue.`; a bare tool loop says `Reached maximum turn limit.` See ConversationalAgent.

**ChatEvent** — A typed event emitted by the conversational agent during a conversation turn (`crates/core/src/chat.rs`): `Retry`, `Token`, `ThoughtDelta`, `ThoughtCompleted`, `ToolCallMade`, `ToolSuccess`, `ToolOutput`, `ToolError`, `ToolProgress`, `ConfirmRequest`, `TokenUsage`, `LlmCallCompleted`, `ContextWarning`, `Done`, `Error`. Each UI layer renders these according to its visibility settings.

**Chat Session** — See **Session**; the name before 2026-12.

**Client Token** — A daemon's per-start secret in
`~/.koteli/auth/<tcp-port>.token`, readable only by the daemon's user. TCP
clients send it first on every connection; the HTTP API takes it as a bearer
token or a session cookie set by a `koteli-cli dashboard` link. See ADR-0009.
A TCP connection may instead send a named, expiring, revocable client token
(`kt1_…`) that `koteli-cli pair` issues; see
[client tokens](agents/interaction-model.md#client-tokens) and ADR-0016.

**CLI** — Command-line interface for interacting with the system (`koteli-cli chat`, `koteli-cli task list`, `koteli-cli status`, etc.). `koteli-cli task create` was removed by [ADR-0012](adr/0012-sessions-own-orchestration.md): only agents create tasks.

**Code Graph** — The daemon's syntactic index of a project's Rust files (`koteli-semantic`, served by `koteli-application::code_graph`): where names are defined, which calls name them, and who calls whom. Chat turns query it with `find_symbol`, `find_references`, `call_graph`, and `module_graph`; task workers receive a Code Map from it. It resolves no types; see Edge Provenance and [semantic indexing](operations/semantic-indexing.md).

**Code Map** — Text projected from the Code Graph into a task worker's
context: each definition in the task's Rust files with its callers, its
callees, how each call was matched, and the headers of definitions elsewhere.
At most 16 KiB; it states what it could not cover. See ADR-0008.

**CodeWorkerAgent** — The concrete `koteli-agents` behavior for a validated
file-scoped code task. It consumes an immutable `WorkerContext`, runs the
shared model/tool loop against a capability-scoped repository, and returns
deterministically ordered file changes. It is intentionally not a
general-purpose knowledge worker.

**Cognitive Integrity** — How far an agent's recognized world stays consistent with authoritative World State. See [semantic/cognitive-state.md](semantic/cognitive-state.md).

**Cognitive State** — What an agent knows, believes, assumes, hypothesizes, and intends; may be wrong, unlike World State. See [semantic/cognitive-state.md](semantic/cognitive-state.md).

**Cognitive Transaction** — Reasoning against a world version whose preconditions are validated before commit; on mismatch the runtime re-observes, then rebases or replans. See [semantic/cognitive-transaction.md](semantic/cognitive-transaction.md).

**Commit** — The act of merging a validated change proposal into the main codebase.

**Complexity Score** — A deterministic 0.00–1.00 measure of a task's plan, from which its Model Tier follows. See [model router](operations/model-router.md#what-exists-today).

**Consistency Level** — The strength of consistency guarantee for a resource: Strong, Eventual, or Causal.

**Context** — The information passed to an agent/LLM for a task. Composed from memory layers and compressed by the knowledge compression pipeline.

**Context Assembly** — *(Superseded by [ADR-0010](adr/0010-semantic-world-direction.md))* Constructing a task's context from the withdrawn memory hierarchy. See Context Compiler.

**Context Compiler** — The boundary that projects structured state into the bounded context of one model call. The worker Code Map is its first projection. See [semantic/context-compiler.md](semantic/context-compiler.md).

**Context Pollution** — Degradation of AI response quality caused by irrelevant or outdated information in the context.

**Conversation** — The user-and-model chat inside a **Session**: its messages, with their tool calls and results, which a turn reads as its history and compaction shortens. Not the unit of work: before 2026-12 the word also named the session itself (`conversation.*` methods, `conversation_id`), as the old names kept for one release still do ([session namespace migration](migrations/2026-12-session-namespace.md)).

**ConfirmRequest** — A ChatEvent variant emitted when the conversational agent wants to perform a destructive operation (`write_file`, `edit_file`, `bash`) and `allow_destructive` is false. The UI pauses and prompts the user to accept or deny.

**ConversationalAgent** — An interactive AI agent that runs a REPL loop with tool-use capability. Users drive koteli through natural language: ask questions, search code, read/write files, run commands, or spawn coding child agents. Emits a `ChatEvent` stream that UI layers render. Uses `SamplingBackend` for LLM inference and a `Tool` registry for tool execution.

**Conversation Turn** — See **Turn**.

**Coordinator** — The `koteli-agents` behavior that runs one child task per step of a task's execution plan and observes their outcomes ([worker agent](agents/worker-agent.md#coordinator-behavior)). Validation and commit are separate responsibilities of `TransactionalWorkflowDriver`.

**CRDT (Conflict-Free Replicated Data Type)** — A data structure that allows concurrent edits that mathematically guarantee convergence without coordination.

## D

**DAG (Directed Acyclic Graph)** — The structure of task dependencies. A task DAG must have no cycles.

**Deadlock** — A state where two agents each hold a lock the other needs. See failure mode 20 in the [failure mode catalog](quality/failure-mode.md).

**Dependency Pruning** — Removing unnecessary dependency files from context to reduce token usage.

**Development Priority** — The default order in which agents select unassigned development work: Design > Not Yet Documented > Partial > Done. Only a recorded override (security, a blocking defect, a needed dependency, or the user) changes it. See [quality/agent-development-flow.md](quality/agent-development-flow.md#priority-classes).

**Deterministic Core** — The components of the system that are fully deterministic and testable: scheduler, event bus, validation pipeline, repository, semantic index.

**Domain** — A logical boundary grouping related code (e.g., "auth", "api", "frontend") in the design of the [agent model](agents/agent-model.md#agent-hierarchy).

**Domain Lead** — A long-lived agent that owns a domain's context in the design of the [agent model](agents/agent-model.md#agent-hierarchy).

**Domain Memory** — *(Superseded by [ADR-0010](adr/0010-semantic-world-direction.md))* A layer of the withdrawn memory hierarchy. See Semantic Memory.

## E

**Edge Provenance** — How a code-graph call edge was matched to its
definition: `qualified`, `self method`, `import`, `by name`, or `macro`. Method calls on
any other value match by method name only and are summarized rather than
listed, because syntax cannot see the receiver's type.

**Entity** — A stable semantic subject — service, task, requirement, bug — whose identity survives changes to its description, state, or evidence. See [semantic/entity-model.md](semantic/entity-model.md).

**Escalation** — In the [MCP architecture](mcp/architecture.md), delegating a tool call from a child node to its parent when the child lacks the required capability: the parent executes the operation on behalf of the child and returns the result. For models, see Fallback Chain.

**Ephemeral Context** — *(Superseded by [ADR-0010](adr/0010-semantic-world-direction.md))* The per-call context layer of the withdrawn memory hierarchy. See Context Compiler.

**Episodic Memory** — *(Superseded by [ADR-0010](adr/0010-semantic-world-direction.md))* Past outcomes in the withdrawn memory hierarchy; semantic memory keeps decisions, failures, and events as blocks. See Semantic Memory.

**Event** — A typed message on the event bus representing something that happened in the system.

**Event Bus** — The bounded publish/subscribe observation boundary. Runtime
commands and worker outcomes use separate reliable channels; correctness does
not depend on live event delivery.

**Event Sourcing** — Storing all authoritative state changes as an append-only sequence from which state is rebuilt. The [event journal](core/event-system.md) is not used that way.

**Evidence Graph** — How claims are supported, challenged, verified, or left unresolved. See [semantic/evidence-graph.md](semantic/evidence-graph.md).

**Execution Mode** — How a task runs: Single, Small Multi-Agent, or Full Orchestrated, chosen by the Adaptive Orchestration Engine and re-evaluated as work proceeds. See [execution modes](core/adaptive-orchestration.md#execution-modes).

**Execution Plan** — The compiled form of a chosen execution mode: roles, contexts, dependencies, permissions, budget, verification criteria, and stop conditions. See [core/adaptive-orchestration.md](core/adaptive-orchestration.md).

**Execution Slice** — One bounded unit of agent execution: at most one model completion, its turn persisted, its operations dispatched, then the worker released. See [core/execution-runtime.md](core/execution-runtime.md).

**Execution Snapshot** — The persisted, versioned execution state of one agent (`koteli_core::execution::ExecutionSnapshot`), enough to rebuild it without process memory. See [core/execution-runtime.md](core/execution-runtime.md#execution-snapshots).

## F

**Extension** — A Claude Code plugin folder the user installs with `koteli-cli extension add`, read for its skills and the MCP servers in its `.mcp.json`, which then reach koteli's turns, nothing of it running inside koteli. See [extensions](agents/conversational-agent.md#extensions), [ADR-0021](adr/0021-extensions-mcp-first.md) and [ADR-0023](adr/0023-extensions-and-project-servers.md).

**First Vertical Slice** — The first end-to-end usable portion of a capability an Initiative builds, crossing the boundaries it needs rather than isolated scaffolding; a real user path can exercise it. See [quality/agent-development-flow.md](quality/agent-development-flow.md#initiative-and-slice-contract).

**Failure Mode** — A specific way the system can fail. Each failure mode has defined detection, recovery, and prevention mechanisms.

**Fallback Chain** — The ordered list of models to try when a call or a task fails: a profile's `fallback` for a call its provider could not serve and its `escalate` for a rejected attempt ([configuration](architecture/configuration.md#agentstoml-and-prompts)), and the tier chain in the design of the [model router](operations/model-router.md).

**Fork** — A new session copied from another's conversation, model, and profile, which starts on a request of its own while the session it came from goes on: `/fork [request]` in the TUI and `koteli-cli chat`, `session.fork` on the wire. See [forks](agents/conversational-agent.md#forks) and [ADR-0022](adr/0022-side-questions-and-forks.md).

## G

**Global Memory** — *(Superseded by [ADR-0010](adr/0010-semantic-world-direction.md))* The top layer of the withdrawn memory hierarchy. See Semantic Memory.

## H

**Human Checkpoint** — A point in the workflow where human approval is required before proceeding.

## I

**Impact Analysis** — Deterministic analysis of what a change to a file or symbol affects. See [world state](semantic/world-state.md#impact-analysis).

**Initiative** — A cohesive development investment with a user-approved outcome, scope, non-goals, slice queue, and exit criteria; at most one is active, recorded in `dev/now.md`. See [quality/agent-development-flow.md](quality/agent-development-flow.md#initiative-and-slice-contract).

**Interaction Class** — What a human input is to the runtime: an answer, a new task, a task injection, a world mutation, or a system command. See [semantic/interaction-routing.md](semantic/interaction-routing.md).

**Isolation** — The principle that workers operate on isolated snapshots and cannot interfere with each other.

## K

**Knowledge Compression** — The process of reducing context to the minimal semantic subset before LLM invocation.

## L

**Lifecycle State** — One of ten states of an agent execution (`created` … `archived`) in `koteli_core::execution::LifecycleState`, changed only through validated transitions. See [core/execution-runtime.md](core/execution-runtime.md#lifecycle).

**LLM (Large Language Model)** — The inference engine used by agents for semantic reasoning. Treated as a pluggable component behind the SamplingBackend trait.

**LLM Session Compaction** — See **Chat Compaction** (same implemented TUI whole-turn flow).

**Lock** — A synchronization mechanism. Repository mutation uses local adapter locks and optimistic content hashes ([consistency model](core/consistency-model.md)); see Semantic Lock.

**Log Store** — The durable cluster log service of the [MCP architecture](mcp/architecture.md).

## M

**Mailbox** — An agent's message queue. Incoming messages are buffered and processed asynchronously.

**MCP (Model Context Protocol)** — A protocol layer for AI tools, the basis of the distributed design in [MCP architecture](mcp/architecture.md). The daemon's own protocol is TCP IPC (length-prefixed JSON, [interaction model](agents/interaction-model.md#tcp-ipc-protocol)), and model calls go through `SamplingBackend`.

**MCP Server** — A program that offers tools over the Model Context Protocol; koteli starts the ones the user configures in `[mcp_servers]` and offers their tools to turns that grant `bash`, each call confirmed. See [ADR-0021](adr/0021-extensions-mcp-first.md).

**Memory Hierarchy** — *(Superseded by [ADR-0010](adr/0010-semantic-world-direction.md))* The earlier four-layer memory design, of which the `MemoryStore` trait is the remnant. See Semantic Memory.

**Memory Pollution** — See Context Pollution.

**Merge** — The process of integrating a validated change proposal into the main codebase.

**Message** — A typed communication unit between agents (TaskRequest, TaskResult, CapabilityRequest, etc.).

**Model Router** — The component that chooses each task's model from its complexity, risk, and cost. See [model router](operations/model-router.md).

**Model Tier** — A category of LLM capability/cost: Fast, Balanced, Powerful, Specialized. See [model router](operations/model-router.md).

**MVCC (Multi-Version Concurrency Control)** — Database-inspired isolation mechanism where each worker sees a consistent snapshot of the repository.

## N

**Negotiation Protocol** — A mechanism for resolving disagreements between agents (voting, arbitration, compromise). See [agent negotiation](vision/roadmap.md#42-agent-negotiation).

**Node** — A process in the distributed cluster of the [MCP architecture](mcp/architecture.md). koteli runs as one process, `kotelid`.

**NodeId** — The identifier of a Node in the [MCP architecture](mcp/architecture.md).

## O

**Observability** — The system's ability to expose internal state through tracing, metrics, logging, and reasoning traces.

**Ownership** — The assignment of code resources to specific domains or agents. Only the owner can make mutable changes.

## P

**Parallelism Detection** — The scheduler's ability to identify tasks that can run concurrently without resource conflicts.

**Pending** — Task state: created but dependencies are not yet resolved.

**Priority** — A numeric value (0–255) determining task ordering in the queue.

**Protocol Crate** — The `koteli-protocol` crate. It owns canonical daemon RPC
method identifiers and the bounded length-prefixed JSON frame codec shared by
client and server. It is distinct from the future MCP design documents.

**Prompt Injection** — A security attack where user content in the prompt subverts system instructions.

## Q

**Queue** — The task queue. Tasks wait here until a worker is available.

## R

**Reasoning Log** — The record of an AI's reasoning for a decision. Attached to events in the [event journal](core/event-system.md).

**Render Block** — The TUI transcript's unit of caching, layout, and invalidation ([ADR-0011](adr/0011-tui-render-blocks.md)): one markdown segment, code block, tool output, or message, identified by id and revision and laid out once per width into ratatui lines whose content maps to its **Text Projection**. Unrelated to **Semantic Block**.

**Repository** — The source control abstraction layer. Provides read/write/snapshot/commit/rollback without exposing git directly.

**Retry** — Task state: a previous attempt failed and the task is being re-executed.

**run_coding_task** — The daemon chat tool through which a turn granted both write and execute hands a scoped code change to the task pipeline and waits for its outcome. The task's commit happens outside the turn's transaction. See [ADR-0006](adr/0006-chat-delegates-coding-tasks.md).

**Root Coordinator** — The top-level coordinator in the design of the [agent model](agents/agent-model.md#agent-hierarchy).

**Run** — One **Turn** executing in the daemon, addressed by `run_id` (`session.attach`, `session.run`, `session.confirm`, `session.undo`): its stream of deltas, its prompts, its result. A session has at most one run at a time. Its Rust types are still named `ChatSession*` (`ChatSessionStartResult`, `ChatSessionDelta`), whose `session_id` is the run, until the old method names go.

## S

**Sampling** — The `sampling/createMessage` method of the [MCP architecture](mcp/architecture.md), for requesting LLM inference from an LLM-enabled node. Not a method of the daemon protocol; see SamplingBackend.

**SamplingBackend** — The core-owned provider-neutral trait that abstracts model invocation. `think` returns a typed `Result<Response, LLMError>` and `think_stream` forwards typed deltas. Infrastructure supplies Anthropic, Gemini, OpenAI-compatible, and `OfflineBackend` adapters behind `model::provider`. Supersedes the legacy **Brain** trait; future MCP sampling may adapt to it but is not the current daemon protocol.

**Sandbox** — An OS-level boundary around what an agent runs, as opposed to the application-level isolation of overlays and capabilities. [Security model](core/security-model.md#process-execution) says which boundary applies where.

**Scheduler** — The deterministic component that manages task ordering, resource allocation, and execution planning.

**Semantic Agent** — An agent that exchanges structured semantic state — observations, claims, hypotheses, intents — with the runtime instead of raw conversation alone. See [semantic/semantic-agent.md](semantic/semantic-agent.md).

**Semantic Block** — The persistent unit of structured information: content with meaning, provenance, scope, state, and relations. See [semantic/semantic-block.md](semantic/semantic-block.md).

**Semantic Conflict** — A conflict where a change breaks a meaning-level contract (trait, interface, schema) even if no file lines overlap.

**Semantic Index** — The deterministic code-understanding layer: the syntactic Code Graph for Rust. See [semantic indexing](operations/semantic-indexing.md).

**Semantic Lock** — A lock on a meaning-level resource such as a trait or an interface. See [ADR-0003](adr/0003-semantic-locking.md).

**Semantic Memory** — Durable, provenance-carrying semantic blocks, entities, evidence, decisions, failures, and unknowns, from which the Context Compiler projects model context. Supersedes the memory hierarchy. See [semantic/semantic-memory.md](semantic/semantic-memory.md).

**Semantic State** — The epistemic status of a semantic object: `UNKNOWN`, `UNVERIFIED`, `PARTIAL`, `VERIFIED`, `FAILED`, `CONFLICT`, `STALE`, or `SUPERSEDED`. See [semantic/semantic-world.md](semantic/semantic-world.md).

**Semantic World** — The shared, structured, versioned representation of the environment koteli operates in; context is a projection of it. See [semantic/overview.md](semantic/overview.md) and ADR-0010.

**Session** — The unit of work a user opens, lists, renames, resumes, and deletes, kept by the daemon per project (`~/.koteli/runtime/<project-hash>/sessions/`, `session.*` methods, `session_id`): its title, unattended mode, standing permissions, its **Conversation**, and its turns, as other agent harnesses call it. Under [ADR-0012](adr/0012-sessions-own-orchestration.md) it is the frame of work: its graph shows and controls the agents orchestrating it, rooted at its chat agent, and the tasks its agents create belong to it. Any client can follow and answer it ([ADR-0015](adr/0015-daemon-owned-conversations.md)).

**Session Task List** — The tasks a session's root agent writes and updates (`pending`, `in_progress`, `done`, `dropped`), kept with the session and shown to its user, who steers it by talking; a task marked done keeps the files it changed and the last check on them. Not the delegated task records `koteli-cli task` lists, which new text calls jobs. See [ADR-0018](adr/0018-session-task-list.md).

**Shared State & Evidence Store** — Where state history, artifact references, verification results, and audit records live, so agent messages carry references instead of copies; built on the Semantic World state. See [core/adaptive-orchestration.md](core/adaptive-orchestration.md#state-delta-protocol).

**Side Question** — A question asked with `/btw` that the session's model answers from the conversation, a running turn's work so far included, with no tools, its answer shown apart from the transcript and never added to the session; the turn is not stopped (`session.side_question`). See [side questions](agents/conversational-agent.md#side-questions) and [ADR-0022](adr/0022-side-questions-and-forks.md).

**Skill** — A folder whose `SKILL.md` names it and says when to use it, followed by instructions, the package the reference harnesses read from shared folders; koteli lists each skill's name and description to the root and loads one with the `skill` tool. See [ADR-0020](adr/0020-skills.md).

**Slice** — The smallest meaningful implementation or discovery step that advances an Initiative, with its own observable acceptance. Not the runtime's Execution Slice. See [quality/agent-development-flow.md](quality/agent-development-flow.md#initiative-and-slice-contract).

**Smart Compaction** — The former name for an uncalled prototype family removed in Phase 10. See Chat Compaction and [chat compaction](architecture/smart-compaction.md).

**Snapshot** — An isolated, immutable view of the repository at a point in time, given to a worker for exclusive access.

**Spawn** — The act of creating a new agent instance for a task.

**State Delta** — A small, versioned update an agent sends its root — progress, a decision, a critical event, or an evidence reference — instead of one final report. See [state delta protocol](core/adaptive-orchestration.md#state-delta-protocol).

**Streamable HTTP** — An MCP transport that uses a single HTTP request with SSE streaming response, for peer A2A connections between sibling nodes in the [MCP architecture](mcp/architecture.md). Enables bidirectional communication without maintaining two separate connections.

**Structural Memory** — Knowledge of the codebase's physical and logical structure: module graph, symbol table, dependencies.

**Subagent** — An agent a root turn starts for one part of its work, in a context of its own, through the `agent` tool: an explorer reads and answers, a change agent writes its part's files through the root turn's staged writes. It starts from a brief the system compiles, not from the conversation, starts no agent of its own, and only its final answer returns to the root. Not a delegated task of the older pipeline. See [ADR-0024](adr/0024-subagents.md).

**Suspension** — A paused agent state that preserves state and snapshot without consuming execution resources.

**Surface** — A TUI block style ([ADR-0011](adr/0011-tui-render-blocks.md)) that fills a block's width with a background, pads it by one column on each side, and may add a dimmed header and an accent bar, in place of border glyphs.

**SystemError** — The top-level error type encompassing all system errors (Task, Agent, Repository, LLM, etc.).

## T

**Task** — A unit of work in the system. Has a kind, state, priority, dependencies, and budget. A task is a part of a session's work and is created only by agents ([ADR-0012](adr/0012-sessions-own-orchestration.md), [task system](core/task-system.md)).

**Task Graph** — The DAG of task dependencies. The scheduler traverses this graph to determine execution order.

**Task Injection** — Work a user adds while a task runs, becoming a task or dependency rather than transcript text. See [semantic/interaction-routing.md](semantic/interaction-routing.md).

**Task Memory** — *(Superseded by [ADR-0010](adr/0010-semantic-world-direction.md))* A layer of the withdrawn memory hierarchy. See Context Compiler.

**Taught Memory** — Preferences, corrections, and decisions the user states, kept in Markdown files the user can edit (`~/.koteli/MEMORY.md` for every project, and one per project under the runtime directory) and given to every turn and worker as the user's own instruction, granting no permission; not the task-outcome items of the project memory. See [ADR-0019](adr/0019-taught-memory.md).

**Terminal Width Profile** — Whether the terminal sizes a multi-code-point grapheme such as `▶️` per cluster or per code point; the TUI measures it once at startup and lays text out with it ([ADR-0011](adr/0011-tui-render-blocks.md)).

**Text Projection** — A **Render Block**'s width-independent plain text: what the reader sees without padding, borders, or other chrome. TUI selection, copy, and search work on it instead of on screen cells ([ADR-0011](adr/0011-tui-render-blocks.md)).

**Token Budget** — A limit on the number of LLM tokens a task can consume. Prevents token runaway.

**Tool** — An executable capability registered with the ConversationalAgent or a worker. Defined by a `ToolDef` (name, description, JSON Schema for args) and an async `call` method. The catalogs and each tool's contract are in [conversational agent](agents/conversational-agent.md#built-in-tool-contracts) and [worker agent](agents/worker-agent.md#boundaries); profile permissions determine which are present.

**ToolCall** — A structured request from the LLM to invoke a tool. Contains `id` (correlation), `name`, and `args` matching the tool's JSON Schema. The `ConversationalAgent` routes `ToolCall`s to the matching `Tool` and returns the `ToolResult` back to the LLM.

**ToolDef** — The definition of a tool exposed to the LLM. Contains `name`, `description`, and `input_schema` (JSON Schema object). Each `SamplingBackend` renders `ToolDef[]` into its native tool format.

**ToolResult** — The output of a tool execution. Either `Text(String)` for success or `Error(String)` for failure. Injected back into the conversation so the LLM can continue reasoning.

**Trace** — A record of a single operation's execution, including timing, tokens, and errors.

**Trait Implementation Graph** — A code graph tracking which types implement which traits. Used for semantic conflict detection.

**Turn** — One user message and what answers it in a **Session**: the model's replies with every tool call and result round-trip between them. A turn executing is a **Run**.

**tree-sitter** — The parser framework behind the Code Graph: it parses Rust for the syntactic index ([semantic indexing](operations/semantic-indexing.md)).

## U

**Unknown** — An explicit record that knowledge is missing; actionable, and never silently turned into true, false, or failure. See [semantic/semantic-block.md](semantic/semantic-block.md).

## V

**Validation Pipeline** — The deterministic checks a change must pass before it merges. The checks that run are listed in [workflow](core/workflow.md#current-checks).

## W

**WAL (Write-Ahead Log)** — An append-only log written before a change is applied, for rollback and replay. No page designs one; the commit manifest of the [repository model](core/repository-model.md#multi-file-transaction-behavior) is the nearest mechanism.

**Worker** — The conceptual ephemeral agent role. The concrete behavior is `CodeWorkerAgent` ([worker agent](agents/worker-agent.md)).

**WorkerContext** — The immutable, validated execution context consumed by
`CodeWorkerAgent`; it contains the task, scoped repository, backend, tool
catalog, model context, prompt, budget, clock, and event sink assembled before
execution.

**Working Memory** — *(Superseded by [ADR-0010](adr/0010-semantic-world-direction.md))* A memory type of the withdrawn memory hierarchy. See Cognitive State.

**World State** — The runtime's authoritative, versioned state of what it controls; only the runtime changes it. See [semantic/world-state.md](semantic/world-state.md).

**World Version** — The identity of one World State; reasoning records the version it read, and commits check it. See [semantic/world-state.md](semantic/world-state.md).

## Related documents

- [Documentation Index](INDEX.md)
- [Document Manifest](document-manifest.md)
- [Architecture](architecture/architecture.md)
