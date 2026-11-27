---
title: MCP Architecture
tags: [mcp, protocol, communication, tools, resources, sampling, agents, distributed]
related: [../architecture/architecture.md, ../agents/agent-model.md, ../core/event-system.md, ../architecture/project-structure.md, ../vision/roadmap.md, ../core/workflow.md]
glossary: [MCP, Node, NodeId, Capability, CapabilityGrant, Log Store, Sampling, A2A, Escalation, Streamable HTTP]
priority: required
reading_order: 5
---

# MCP Architecture

Status: **Partial — design; a node identity (id and rank) and node-signed
capability grants are built ([what exists today](#what-exists-today), I-058
S2); no MCP server, client, node hierarchy, or durable log store** as of
2026-11-27. Unless a section explicitly says Current, the architecture below
is a proposal.

> **⚠️ Aspirational design document.** The distributed cluster model with Node hierarchy,
> signed capability grants, A2A peer connections, Log Store, and log-driven context assembly
> are **not yet implemented**. Current koteli uses a simpler single-process TCP IPC protocol.
> See [`dev/gaps.md`](../../dev/gaps.md) for accurate status.

## Design Principle

MCP is the **protocol layer for the distributed AI cluster**, not a single-agent feature. Every process is a **Node** that exposes an MCP server and connects to other nodes as an MCP client.

| Layer | Pattern | Transport | Timing |
|-------|---------|-----------|--------|
| MCP (tools, resources, sampling, prompts) | Request/response, streaming | HTTP SSE + Streamable HTTP | Future |
| Event Bus (lifecycle, task state) | Async pub/sub coordination | Tokio broadcast in-process (a durable bus is Future) | Current |
| Log Store (audit, context source) | Append-only log over MCP tools + resources | MCP | Future |

MCP is the execution interface (tool calling, resource reading, LLM sampling); the Event Bus is the coordination backbone; the Log Store is the durable record.

## Core Concepts

### Node

Every cluster process is a **Node** running an MCP server and acting as an MCP
client to its parent (escalation, privileged ops), peers (direct A2A), the Log
Store (audit writes, context reads), and external MCP servers (ecosystem tools):

```
Node { id: NodeId, rank: u32, parent: Option<NodeId>,
       capabilities: Vec<Capability>, mcp_endpoint: Url,
       llm_enabled: bool, state: NodeState }
```

### NodeId

`{uuid}-{shorthash}`, e.g. `a1b2c3d4-…-ef1234567890-a8f3c92b`. The shorthash is
`blake3(parent_id + uuid + spawn_params)[..8]`: human-identifiable in logs,
tamper-evident (bound to spawn conditions), and traceable to the parent.

### Rank

Rank orders the escalation path. **Invariant**: `child.rank < parent.rank`,
enforced at spawn time. Rank is an ordering constraint, not a capability
boundary — a node cannot request operations at or above its parent's rank.

```
kotelid (r=100) └── Coordinator (r=90) ├── Backend Lead (r=60) ├── Worker A/B (r=30)
                                     └── Reviewer (r=45)
```

### Capability

Granted explicitly by the parent at spawn time and signed with the parent's key:

```rust
struct Capability { tool: String, constraints: Vec<String> } // e.g. "workspace/read", ["path_prefix=src/auth/*"]
struct CapabilityGrant { node_id: NodeId, parent_signature: Vec<u8>,
                         capabilities: Vec<Capability>, issued_at: SystemTime, expires_at: SystemTime }
```

The child presents the grant with every tool call; the server verifies the
signature chain to a trusted parent, tool membership, constraint satisfaction,
and expiry.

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
                  │  kotelid (r=100)  │ │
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

Spawned children connect as MCP clients to the parent's server; peers connect
directly via Streamable HTTP; all nodes use the Log Store as MCP clients.

## Traffic Flows

### Flow 1: Tool Call (within hierarchy)

```
Worker A (r=30) → POST /mcp/tools/call
{ "method": "tools/call",
  "params": { "name": "workspace/read", "arguments": { "path": "src/auth/mod.rs" } },
  "meta": { "node_id": "<worker-a>", "capability_grant": "<signed-grant>" } }

Receiver verifies: grant signed by the caller's parent → tool in
capabilities → path matches "src/auth/*" → execute → append to Log Store
→ return result.
```

### Flow 2: Peer A2A

Worker A discovers Worker C's endpoint (Event Bus or registry) and calls it
directly over Streamable HTTP, presenting its grant plus its rank. Worker C
verifies the grant chain, executes, logs, and returns.

### Flow 3: Escalation

An unauthorized call returns `isError: true` with the parent's MCP endpoint.
The child then calls `escalate { target_tool, args, reason }` on the parent,
which executes under its own capabilities, logs the proxied call, and returns
the result.

### Flow 4: LLM Sampling

A node with `llm_enabled=false` sends `sampling/createMessage` (with model
hints and cost priority) up the chain to an LLM-enabled node, which routes to
the configured provider, logs token usage, and streams the response back.

## Log Store

Central append-only log; itself a max-rank Node (nothing escalates past it).

| Method | Type | Description |
|--------|------|-------------|
| `log/append` | Tool | Write entry (`force=true` for synchronous fsync) |
| `log/query` | Tool | Filter by node_id, timerange, command pattern |
| `log/replay` | Tool | Stream entries from a sequence number |
| `log/rollback` | Tool | Mark entries as rolled back |
| `log://entries/{seq}` | Resource | Single entry |
| `log://entries?after={seq}&limit=50` | Resource | Batch query |

```rust
struct LogEntry { seq: u64, timestamp: DateTime<Utc>, node_id: NodeId,
    parent_entry: Option<u64>, command: String, context: String,
    params_hash: String, status: LogEntryStatus, // started | completed | failed
    result_hash: Option<String>, rollback_entry: Option<u64> }
```

Durability: async batch flush (100 ms or 1000 entries) normally, synchronous
fsync for spawn/commit/escalate. Planned storage is SQLite first, PostgreSQL
later. Rollback is a mark, not a rewrite: `T46` records `log/rollback T45`,
and replay stops before the rolled-back entry.

## Log-Driven Context Assembly

A future replacement for static file-context prompt assembly: before
`think()`, an agent queries the Log Store (self, peers, parent) plus its own
capabilities and task context, then builds a prompt of role/rank/parent/
capabilities, the last ~20 cluster log entries, in-scope file contexts, and
the execute-or-escalate guidelines — gaining sibling awareness and failure
history that static context lacks.

## Sampling backend baseline

The core-owned `SamplingBackend` port exists today
(`crates/core/src/model/mod.rs`); MCP `sampling/createMessage` remains
aspirational.

### Current

```rust
trait SamplingBackend {
    async fn think(&self, conversation: Conversation)
        -> Result<Response, LLMError>;
    // Optional streaming override; the default impl falls back to
    // think() and forwards the complete reasoning as one delta.
    async fn think_stream(&self, conversation: Conversation, stream_tx: Sender<ChatStreamDelta>)
        -> Result<Response, LLMError>;
}
```

### After

An eventual MCP adapter could translate that port to sampling requests
(`sample` / `sample_stream`), letting any node consume LLM capacity from any
LLM-enabled node with model-hint and cost-priority routing.

| Historical name | Current adapter |
|---|---|
| MockBrain | OfflineBackend |
| AnthropicBrain | AnthropicBackend |
| OpenAICompatBrain | OpenAiCompatibleBackend |
| GeminiBrain | GeminiBackend |
| OpencodeBrain | removed; compatible Zen sampling uses the OpenAI-compatible adapter |

## Implementation Phases

Each phase produces a working, testable system.

| Phase | What | Key Deliverable | Depends On |
|---|---|---|---|
| **M1** | Shared conversation types | `Message`, `MessageRole`, `Conversation` in shared crate | — |
| **M2** | kotelid as MCP server | MCP HTTP SSE endpoint alongside existing TCP/HTTP (port TBD; :42138 is the dashboard) | M1 |
| **M3** | MCP agent tool loop | MCP client in agents crate; agents call parent tools via MCP | M2 |
| **M4** | Node model + rank | Node, NodeId, Capability, signed grants, spawn-time rank invariant | M1 |
| **M5** | Log Store | log/append, log/query, log/replay; async batch + force modes | M2 |
| **M6** | Log-driven context | Agent reads Log Store before think() | M5 |
| **M7** | Peer A2A | Direct Streamable HTTP between siblings with grant verification | M4 |
| **M8** | Escalation protocol | Unauthorized → escalate tool → parent proxy | M7 |
| **M9** | External MCP servers | User-configurable servers in koteli.toml with lifecycle management | M3 |
| **M10** | MCP sampling | `sampling/createMessage` on LLM-enabled nodes | M2 |

## File Map

New files: `crates/shared/src/{conversation,node,log_entry}.rs` (M1/M4/M5);
`crates/infrastructure/src/mcp/{mod,server,client,transport,auth,sampling}.rs`
(M2/M3/M4/M10); `crates/core/src/{log_store,context}.rs` (M5/M6);
`crates/agents/src/{mcp_client,escalation}.rs` (M3/M8);
`apps/kotelid/src/mcp_server.rs` (M2). Modified: the three crate roots plus
`agents/lib.rs` for module registration; `core/event.rs` for the critical-event
→ Log Store bridge; `core/runtime/` for MCP tool execution;
`infrastructure/model/` for a future MCP bridge around the core-owned
`SamplingBackend` (existing provider adapters stay behind the port);
`kotelid/{config,main}.rs` for MCP server config and startup.

## Key Architecture Decisions

| Decision | Choice | Rationale |
|----------|--------|-----------|
| MCP vs existing API | Alongside initially, migrate later | No breaking changes |
| A2A transport | Streamable HTTP | Single connection, bidirectional, MCP-native |
| Permission model | Signed capability grants from parent | Auditable, tamper-evident |
| Log Store durability | Async batch + force flag | Performance + safety |
| Log → Context | Agents read Log Store before think() | Full cluster state awareness |
| Event Bus + Log Store | Both, complementary | Fast coordination + durable audit |
| Sampling | Bridge the core port to MCP | Dynamic LLM routing across cluster |
| Node identity | UUID + shorthash | Global uniqueness + human-readable |

## Relationship with Existing Architecture

- **Agent Model**: spawn creates a child Node with rank and capabilities;
  tool execution goes via MCP to the parent; lifecycle states are unchanged —
  MCP is the execution interface, not the lifecycle.
- **Event System**: the Bus stays primary for coordination; critical events
  (spawn, complete, fail) are mirrored to the Log Store; replay/rollback/audit
  move to the Log Store. MCP complements, never replaces, the Bus.
- **Workflow**: the execution path in `docs/core/workflow.md` is unchanged in
  shape; agent-tool interaction goes through MCP and each step gains a Log
  Store audit trail.

---

## What exists today

Each `kotelid` has a node identity (I-058 S2): `~/.koteli/node.json`
(`format`, `node_id`, `rank` from `[node] rank`, `created_at`) and
`~/.koteli/node.key` (32 random bytes, mode 0600, never logged or sent);
a damaged or half identity stops the daemon at start, and deleting both
gives it a new one, voiding its earlier grants. The capability grants it
compiles for each worker are signed with that key (`SignedGrant`, keyed
BLAKE3: one node signs and checks its own;
[security model](../core/security-model.md#signed-grants)). There is no
second node, no rank-based routing, and no MCP transport.

## Related documents

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | The system architecture MCP connects |
| [Agent Model](../agents/agent-model.md) | Agents use MCP for tool execution and A2A |
| [Event System](../core/event-system.md) | MCP complements the Event Bus |
| [Workflow](../core/workflow.md) | Workflow steps use MCP for agent-tool interaction |
| [Project Structure](../architecture/project-structure.md) | New crate files and modified paths |
| [Roadmap](../vision/roadmap.md) | Product phases whose tools/orchestration surface MCP would serve (MCP itself is unscheduled) |
| [Configuration](../architecture/configuration.md) | External MCP server config in koteli.toml |
