---
title: MCP Architecture
tags: [mcp, protocol, communication, tools, resources, sampling, agents, distributed]
related: [../architecture/architecture.md, ../agents/agent-model.md, ../core/event-system.md, ../architecture/project-structure.md, ../vision/roadmap.md, ../core/workflow.md]
glossary: [MCP, Node, NodeId, Capability, CapabilityGrant, Log Store, Sampling, A2A, Escalation, Streamable HTTP]
priority: required
reading_order: 5
---

# MCP Architecture

Status: **Future design; no MCP server, client, node hierarchy, or durable log
store is implemented** as of 2026-07-26. Unless a section explicitly says
Current, the architecture below is a proposal.

> **⚠️ Aspirational design document.** The distributed cluster model with Node hierarchy,
> signed capability grants, A2A peer connections, Log Store, and log-driven context assembly
> are **not yet implemented**. Current kxai uses a simpler single-process TCP IPC protocol.
> See [`dev/gaps.md`](../../dev/gaps.md) for accurate status.

## Design Principle

MCP is the **protocol layer for the distributed AI cluster**, not a single-agent feature. Every process in the cluster is a **Node** that exposes itself as an MCP server and connects to other nodes as an MCP client.

MCP handles the **synchronous request/response** paths — tool execution, resource access, LLM inference — while the existing Event Bus handles the **asynchronous pub/sub** coordination. They are complementary:

| Layer | Protocol | Pattern | Transport | Timing |
|-------|----------|---------|-----------|--------|
| MCP | Tools + Resources + Sampling + Prompts | Request/Response, Streaming | HTTP SSE + Streamable HTTP | Future |
| Event Bus | Pub/sub event stream | Async coordination | Tokio broadcast → NATS | Current in-process; NATS Future |
| Log Store | Append-only log | Durable audit + context | MCP (tools + resources) | Future |

The Event Bus is the coordination backbone (lifecycle events, task state changes). MCP is the execution interface (tool calling, resource reading, LLM sampling). The Log Store is the durable record (audit trail, context source for agents).

## Core Concepts

### Node

Every running process in the cluster is a **Node**:

```
Node
 ├── id: NodeId
 ├── rank: u32
 ├── parent: Option<NodeId>
 ├── capabilities: Vec<Capability>
 ├── mcp_endpoint: Url
 ├── llm_enabled: bool
 └── state: NodeState
```

Each node runs an MCP server and connects as an MCP client to:
- **Parent node** — for escalation and privileged operations
- **Peer nodes** — for direct A2A communication
- **Log Store** — for audit writes and context reads
- **External MCP servers** — for ecosystem tool access

### NodeId

`{uuid}-{shorthash}` — e.g., `a1b2c3d4-e5f6-7890-abcd-ef1234567890-a8f3c92b`

The UUID guarantees global uniqueness. The shorthash (blake3(parent_id + uuid + spawn_params)[..8]) is derived from spawn-time context:

- Human-identifiable in logs via the 8-character suffix
- Tamper-evident — the hash binds the id to its spawn conditions
- Traceable to parent — parent_id is part of the hash input

### Rank

Rank determines the parent-child ordering and escalation path.

**Invariant**: `child.rank < parent.rank` — enforced at spawn time.

```
kxaid (r=100)
  └── Coordinator (r=90)
        ├── Backend Lead (r=60)
        │     ├── Worker A (r=30)
        │     └── Worker B (r=30)
        └── Reviewer (r=45)
```

Capabilities are explicitly granted at spawn time. Rank is an ordering constraint, not a capability boundary. A node cannot request operations at or above its parent's rank.

### Capability

Capabilities are **explicitly granted by the parent at spawn time** and signed with the parent's key.

```rust
struct Capability {
    tool: String,             // "workspace/read"
    constraints: Vec<String>, // ["path_prefix=src/auth/*"]
}

struct CapabilityGrant {
    node_id: NodeId,
    parent_signature: Vec<u8>,       // signed by parent
    capabilities: Vec<Capability>,
    issued_at: SystemTime,
    expires_at: SystemTime,
}
```

The child presents this signed grant with every MCP tool call. The receiving server verifies:
1. Grant is signed by a trusted parent (chain verified up to root)
2. Tool is listed in capabilities
3. All constraints are satisfied
4. Grant has not expired

## MCP Connection Topology

```
                    ┌──────────────────────────────────┐
                    │         Log Store Service         │
                    │  rank: max                        │
                    │  MCP tools: log/append, log/query │
                    │  MCP resources: log://entries/*   │
                    └────────▲──────────▲───────────────┘
                             │ MCP      │ MCP
                    ┌────────┴────────┐ │
                    │  kxaid (r=100)  │ │
                    │  MCP server     ├─┘
                    │  + client       │
                    └────────┬────────┘
                             │ MCP (parent-child)
                    ┌────────┴────────┐
                    │ Coordinator      │
                    │ (r=90)          │
                    │ MCP svr + cli   │
                    └────────┬────────┘
                    ┌────────┼────────┐
                    │        │        │
              ┌─────┴──┐ ┌──┴────┐  ┌┴──────┐
              │Backend │ │Front  │  │Review │
              │Lead    │ │Lead   │  │er     │
              │(r=60)  │ │(r=55) │  │(r=45) │
              └──┬─────┘ └───────┘  └───────┘
         ┌───────┼───────┐
         │       │       │
     ┌───┴─┐ ┌───┴─┐ ┌──┴──┐
     │Wkr A│ │Wkr B│ │Wkr C│
     │r=30 │ │r=30 │ │r=25 │
     └─────┘ └─────┘ └─────┘
        │◄──── A2A MCP (Streamable HTTP) ────►│
```

Parent-child arrows: spawned child connects as MCP client to parent's MCP server.
Peer arrows: nodes connect directly via Streamable HTTP for A2A.
Log Store: all nodes connect to the Log Store as MCP clients.

## Traffic Flows

### Flow 1: Tool Call (within hierarchy)

```
Worker A (r=30) → Parent kxaid (r=100):

POST /mcp/tools/call
{
    "method": "tools/call",
    "params": {
        "name": "workspace/read",
        "arguments": { "path": "src/auth/mod.rs" }
    },
    "meta": {
        "node_id": "<worker-a-node-id>",
        "capability_grant": "<signed-grant>"
    }
}

kxaid verifies:
  ✓ Grant signed by Worker A's parent (Backend Lead, r=60)
  ✓ "workspace/read" in capabilities
  ✓ path matches allowed prefix "src/auth/*"
  → Execute
  → Log Store: "Worker A | workspace/read src/auth/mod.rs | 420 bytes"
  → Return result
```

### Flow 2: Peer A2A

```
Worker A (r=30, parent=Backend Lead) → Worker C (r=25, parent=Frontend Lead):

Worker A obtains Worker C's MCP endpoint (via Event Bus or registry).
Worker A connects via Streamable HTTP:

POST <worker-c-endpoint>/mcp/tools/call
{
    "method": "tools/call",
    "params": {
        "name": "debug/analyze_log",
        "arguments": { "log_path": "frontend/build.log" }
    },
    "meta": {
        "node_id": "<worker-a-node-id>",
        "capability_grant": "<signed-grant>",
        "rank": 30
    }
}

Worker C:
  ✓ Verifies Worker A's grant signed by Backend Lead (trusted)
  ✓ "debug/analyze_log" in capabilities
  → Execute
  → Log Store: "Worker A → Worker C | debug/analyze_log | success"
  → Return result
```

### Flow 3: Escalation

When a node cannot execute an operation due to insufficient capabilities:

```
Worker A (r=30):
  tools/call workspace/write Cargo.toml → Unauthorized

Response: {
    "isError": true,
    "content": [{
        "type": "text",
        "text": "unauthorized: 'workspace/write' not in capabilities.
                 Escalate to parent at mcp://backend-lead:42140"
    }]
}

Worker A → Backend Lead (r=60, parent):
  tools/call escalate {
    target_tool: "workspace/write",
    args: { path: "Cargo.toml", content: "..." },
    reason: "need to add serde dependency"
  }

Backend Lead:
  ✓ Has "workspace/write" capability
  → Execute on behalf of Worker A
  → Log Store: "Backend Lead | escalate workspace/write (for Worker A) | success"
  → Return result to Worker A
```

### Flow 4: LLM Sampling

```
Worker A (r=30, llm_enabled=false) needs LLM inference:

Worker A → Backend Lead (r=60):
  sampling/createMessage {
    messages: [...conversation...],
    modelPreferences: {
      hints: [{ name: "claude-sonnet" }],
      costPriority: 0.7
    }
  }

Backend Lead → kxaid (r=100, llm_enabled=true):
  Forwards sampling request

kxaid routes to configured provider (Anthropic/OpenAI/Gemini):
  → Log Store: "Worker A (via Backend Lead) | sampling | 340 tokens"
  → Stream response back through the chain
```

## Log Store

The Log Store is a central append-only log service. It is itself a Node with maximum rank (rank=max — no one can escalate past it).

### MCP Interface

| Method | Type | Description |
|--------|------|-------------|
| `log/append` | Tool | Write entry. `force=true` for synchronous fsync |
| `log/query` | Tool | Query by node_id, timerange, command pattern |
| `log/replay` | Tool | Stream entries from a sequence number |
| `log/rollback` | Tool | Mark entries as rolled back |
| `log://entries/{seq}` | Resource | Single entry |
| `log://entries?after={seq}&limit=50` | Resource | Batch query |

### Entry Schema

```rust
struct LogEntry {
    seq: u64,
    timestamp: DateTime<Utc>,
    node_id: NodeId,
    parent_entry: Option<u64>,       // causal parent
    command: String,                  // "tool:workspace/read"
    context: String,                  // "read src/auth/mod.rs for auth flow"
    params_hash: String,              // blake3 of full parameters
    status: LogEntryStatus,           // started | completed | failed
    result_hash: Option<String>,
    rollback_entry: Option<u64>,      // if this entry rolls back another
}
```

### Durability

- **Normal writes**: async batch flush (100ms or 1000 entries)
- **Force writes**: synchronous fsync (for spawn, commit, escalate)
- **Storage**: SQLite now → PostgreSQL in Phase 5

### Rollback

```
1. Entry T45 makes a change
2. T46 discovers T45 was wrong → T46 writes log/rollback T45
3. T45.rollback_entry = T46
4. Log replay up to T44 restores state
```

### Query Patterns

```
log/query { filter: { node_id: "A", after: "T1" } }
log/query { filter: { parent_entry: "42" } }       // causal chain
log/query { filter: { command: "tool:workspace/write" }, limit: 50 }
log/replay { after: 42 }                           // streaming
```

## Log-Driven Context Assembly

Replaces the current `build_system_prompt(target_paths)` with a dynamic, state-aware approach.

### Before think(), an agent:

1. Queries Log Store for recent entries (itself, peers, parent)
2. Queries own state for capabilities and task context
3. Assembles system prompt from:

```
=== SYSTEM ===
You are a {role} agent (Node {node_id.shorthash}).
Rank: {rank}. Parent: {parent.shorthash} ({parent.mcp_endpoint}).
Capabilities: {tool_list}
Task: {task.description}

=== RECENT CLUSTER STATE (last 20 log entries) ===
T42: Backend Lead spawned Worker A (r=30) — add-auth
T43: Worker A | workspace/read src/auth/mod.rs — 420 bytes
T44: Worker A | test/run — 5/6 passed, login_flow fails
T45: Worker A → Backend Lead | escalate write Cargo.toml

=== FILES IN SCOPE ===
{file_contexts from snapshot}

=== GUIDELINES ===
- Operations within capabilities: execute via MCP tools
- Unauthorized: escalate to parent via escalate tool
- Check the log before acting — know what already happened
```

| Current (build_system_prompt) | Future (Log Store query) |
|---|---|
| Static file context | Dynamic cluster state |
| No awareness of siblings | Full parallel work awareness |
| No failure history | Failure history in context |
| Manual retry context | Automatic log-driven context |

## Sampling backend baseline

The legacy `Brain` refactor is already complete. The current core-owned
`SamplingBackend` is an in-process port; MCP `sampling/createMessage` remains
aspirational.

### Current

```rust
trait SamplingBackend {
    async fn think(&self, conversation: Conversation)
        -> Result<Response, LLMError>;
}
```

### After

An eventual MCP adapter could translate that port to a sampling request:

```rust
trait SamplingBackend {
    async fn sample(&self, request: SamplingRequest) -> SamplingResponse;
    async fn sample_stream(&self, request: SamplingRequest) -> SamplingStream;
}
```

When an LLM-enabled node receives `sampling/createMessage`, it routes to the appropriate `SamplingBackend` based on model hints and cost priorities.

| Historical name | Current adapter |
|---|---|
| MockBrain | OfflineBackend |
| AnthropicBrain | AnthropicBackend |
| OpenAICompatBrain | OpenAiCompatibleBackend |
| GeminiBrain | GeminiBackend |
| OpencodeBrain | removed; compatible Zen sampling uses the OpenAI-compatible adapter |

### Impact

- Any node can request LLM from any LLM-enabled node via MCP
- Dynamic model routing: cheap model first, escalate on failure
- Load-balanced LLM access across the cluster
- Model access control by node rank

## Implementation Phases

Each phase produces a working, testable system.

| Phase | What | Key Deliverable | Depends On |
|---|---|---|---|
| **M1** | Conversation → kxai_shared | `Message`, `MessageRole`, `Conversation` in shared crate | — |
| **M2** | kxaid as MCP server | MCP HTTP SSE server on :42138. Tools: task/create, agent/spawn, workspace/read. Alongside existing TCP/HTTP. | M1 |
| **M3** | MCP agent tool loop | MCPClient in agents crate. Agent calls tools via MCP to parent. | M2 |
| **M4** | Node model + rank | Node, NodeId, Capability, signed grants. Rank invariant at spawn. | M1 |
| **M5** | Log Store | log/append, log/query, log/replay. Async batch + force modes. | M2 |
| **M6** | Log-driven context | Agent reads Log Store before think(). Replaces build_system_prompt(). | M5 |
| **M7** | Peer A2A | Direct MCP (Streamable HTTP) between siblings. Capability verification. | M4 |
| **M8** | Escalation protocol | Standardized unauthorized → escalate tool → parent proxy. | M7 |
| **M9** | External MCP servers | User-configurable MCP servers in kxai.toml. Lifecycle management. | M3 |
| **M10** | Brain → MCP sampling | Brain becomes SamplingBackend. sampling/createMessage on LLM-enabled nodes. | M2 |

## File Map

### New Files

| File | Phase | Content |
|------|-------|---------|
| `crates/shared/src/conversation.rs` | M1 | Message, MessageRole, Conversation |
| `crates/shared/src/node.rs` | M4 | Node, NodeId, Capability, CapabilityGrant |
| `crates/shared/src/log_entry.rs` | M5 | LogEntry, LogEntryStatus |
| `crates/infrastructure/src/mcp/mod.rs` | M2 | MCP module root |
| `crates/infrastructure/src/mcp/server.rs` | M2 | MCP HTTP SSE server |
| `crates/infrastructure/src/mcp/client.rs` | M3 | MCP client |
| `crates/infrastructure/src/mcp/transport.rs` | M2 | Streamable HTTP transport |
| `crates/infrastructure/src/mcp/auth.rs` | M4 | Capability grant verification |
| `crates/infrastructure/src/mcp/sampling.rs` | M10 | MCP sampling bridge |
| `crates/core/src/log_store.rs` | M5 | Log Store implementation |
| `crates/core/src/context.rs` | M6 | Log-driven context assembly |
| `crates/agents/src/mcp_client.rs` | M3 | Agent MCP client integration |
| `crates/agents/src/escalation.rs` | M8 | Escalation flow handler |
| `apps/kxaid/src/mcp_server.rs` | M2 | kxaid MCP server setup |

### Modified Files

| File | Phase | Change |
|------|-------|--------|
| `crates/infrastructure/src/model/mod.rs` | M10 | Add a future MCP bridge around the core-owned SamplingBackend |
| `crates/infrastructure/src/model/*.rs` | M10 | Existing provider adapters remain behind the core port |
| `crates/shared/src/lib.rs` | M1, M4, M5 | Add conversation, node, log_entry modules |
| `crates/infrastructure/src/lib.rs` | M2 | Add mcp module |
| `crates/core/src/lib.rs` | M5, M6 | Add log_store, context modules |
| `crates/agents/src/lib.rs` | M3, M8 | Add mcp_client, escalation modules |
| `crates/core/src/event.rs` | M5 | Critical events → Log Store bridge |
| `crates/core/src/runtime.rs` | M3 | Tool execution → MCP client |
| `apps/kxaid/src/config.rs` | M9 | MCP server config parsing |
| `apps/kxaid/src/main.rs` | M2 | Start MCP server alongside TCP/HTTP |

## Key Architecture Decisions

| Decision | Choice | Rationale |
|----------|--------|-----------|
| MCP vs existing API | Alongside initially, migrate later | No breaking changes |
| A2A transport | Streamable HTTP | Single connection, bidirectional, MCP-native |
| Permission model | Signed capability grants from parent | Auditable, tamper-evident |
| Log Store durability | Async batch + force flag | Performance + safety |
| Log → Context | Agents read Log Store before think() | Full cluster state awareness |
| Event Bus + Log Store | Both, complementary | Fast coordination + durable audit |
| Brain → Sampling | Refactor behind MCP | Dynamic LLM routing across cluster |
| Node identity | UUID + shorthash | Global uniqueness + human-readable |

## Relationship with Existing Architecture

### Agent Model (docs/agents/agent-model.md)

- Agent spawn: parent creates child Node with rank and capabilities
- Agent execution: calls tools via MCP to parent, not direct function calls
- Agent communication: Event Bus for async coordination, MCP for sync tool/A2A
- Agent lifecycle states: unchanged. MCP is the execution interface, not the lifecycle.

### Event System (docs/core/event-system.md)

- Event Bus remains the primary coordination mechanism
- Critical events (spawn, complete, fail) mirrored to Log Store via MCP
- Event sourcing (replay, rollback, audit) handled by Log Store
- MCP complements, does not replace, the Event Bus

### Workflow (docs/core/workflow.md)

- 8-step workflow unchanged: Task → Schedule → Spawn → Snapshot → AI Think → Validate → Proposal → Merge
- Agent-tool interaction in steps 3-5 now goes through MCP
- Log Store provides the audit trail for each step

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | The system architecture MCP connects |
| [Agent Model](../agents/agent-model.md) | Agents use MCP for tool execution and A2A |
| [Event System](../core/event-system.md) | MCP complements the Event Bus |
| [Workflow](../core/workflow.md) | Workflow steps use MCP for agent-tool interaction |
| [Project Structure](../architecture/project-structure.md) | New crate files and modified paths |
| [Roadmap](../vision/roadmap.md) | MCP implementation spans Phase 2-5 |
| [Configuration](../architecture/configuration.md) | External MCP server config in kxai.toml |
