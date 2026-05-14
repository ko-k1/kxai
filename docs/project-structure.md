---
title: Project Structure
tags: [project, structure, crates, layout, organization]
related: [architecture.md, configuration.md]
glossary: [Project Structure, Crate Layout, Dependency Direction, Feature Flag, Role vs Runtime]
priority: required
reading_order: 0
---

# Project Structure

## Recommended Crate Layout

The project follows the principle that **"role" and "runtime" must be separated** — the core runtime is like an OS kernel, and agents are user-space processes that run on top of it.

```
ai-cluster/
│
├── Cargo.toml                  # Workspace root
├── Cargo.lock
├── rust-toolchain.toml         # Rust version pinning
├── .clippy.toml                # Lint configuration
│
├── crates/
│   │
│   ├── core/                   # === RUNTIME KERNEL ===
│   │   │                       # No AI dependency. Deterministic. Pluggable.
│   │   │
│   │   ├── Cargo.toml
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── agent/          # Agent trait, lifecycle, mailbox
│   │   │   │   ├── mod.rs
│   │   │   │   ├── lifecycle.rs
│   │   │   │   ├── mailbox.rs
│   │   │   │   └── traits.rs
│   │   │   ├── task/           # Task model, state machine, dependency graph
│   │   │   │   ├── mod.rs
│   │   │   │   ├── state.rs
│   │   │   │   ├── dag.rs
│   │   │   │   └── budget.rs
│   │   │   ├── event/          # Event types, bus, sourcing
│   │   │   │   ├── mod.rs
│   │   │   │   ├── bus.rs
│   │   │   │   ├── sourcing.rs
│   │   │   │   └── types.rs
│   │   │   ├── message/        # Inter-agent message protocol
│   │   │   │   ├── mod.rs
│   │   │   │   └── types.rs
│   │   │   ├── memory/         # Memory layers (global/domain/task)
│   │   │   │   ├── mod.rs
│   │   │   │   ├── global.rs
│   │   │   │   ├── domain.rs
│   │   │   │   ├── task.rs
│   │   │   │   └── cache.rs
│   │   │   ├── scheduler/      # Task scheduling, resource management
│   │   │   │   ├── mod.rs
│   │   │   │   ├── topological.rs
│   │   │   │   └── resource.rs
│   │   │   ├── runtime/        # Agent runtime, coordination
│   │   │   │   ├── mod.rs
│   │   │   │   └── coordinator.rs
│   │   │   └── types/          # Shared types (ids, errors, etc.)
│   │   │       ├── mod.rs
│   │   │       ├── id.rs
│   │   │       └── error.rs
│   │   │
│   │   ├── tests/              # Core runtime unit tests
│   │   │   └── ...
│   │   └── benches/            # Core runtime benchmarks
│   │       └── ...
│   │
│   ├── infrastructure/         # === PLUGGABLE BACKENDS ===
│   │   │                       # Implementations of core traits
│   │   │
│   │   ├── Cargo.toml
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── repository/     # Git-backed repository
│   │   │   │   ├── mod.rs
│   │   │   │   ├── git_impl.rs
│   │   │   │   ├── mock_impl.rs
│   │   │   │   └── tempdir_impl.rs
│   │   │   ├── storage/        # Persistence (SQLite → PostgreSQL)
│   │   │   │   ├── mod.rs
│   │   │   │   ├── sqlite.rs
│   │   │   │   └── schema.rs
│   │   │   ├── queue/          # Event/message queue backend
│   │   │   │   ├── mod.rs
│   │   │   │   ├── memory.rs
│   │   │   │   ├── nats.rs
│   │   │   │   └── redis.rs
│   │   │   ├── llm/            # LLM adapter implementations
│   │   │   │   ├── mod.rs      # Brain trait, Context, Response, re-exports
│   │   │   │   ├── mock.rs
│   │   │   │   ├── openai_compat.rs  # OpenAI + ~10 compatible providers
│   │   │   │   ├── anthropic.rs
│   │   │   │   ├── gemini.rs
│   │   │   │   └── opencode.rs  # Native opencode serve adapter
│   │   │   └── sandbox/        # Worker isolation backends
│   │   │       ├── mod.rs
│   │   │       ├── worktree.rs
│   │   │       ├── container.rs
│   │   │       └── tempdir.rs
│   │   │
│   │   └── tests/
│   │       └── ...
│   │
│   ├── semantic/               # === CODE UNDERSTANDING ===
│   │   │                       # Deterministic, no AI involvement
│   │   │
│   │   ├── Cargo.toml
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── parser/         # tree-sitter based AST parser
│   │   │   │   ├── mod.rs
│   │   │   │   ├── rust.rs
│   │   │   │   └── typescript.rs
│   │   │   ├── symbols/        # Symbol resolution
│   │   │   │   ├── mod.rs
│   │   │   │   └── resolver.rs
│   │   │   ├── graph/          # Code graphs (dependency, call, ownership)
│   │   │   │   ├── mod.rs
│   │   │   │   ├── dependency.rs
│   │   │   │   ├── call.rs
│   │   │   │   └── ownership.rs
│   │   │   └── indexing/       # Persistent index
│   │   │       ├── mod.rs
│   │   │       └── store.rs
│   │   │
│   │   └── tests/
│   │       └── ...
│   │
│   ├── agents/                 # === BUILT-IN AGENTS ===
│   │   │                       # Plugin-like, run on core runtime
│   │   │
│   │   ├── Cargo.toml
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── backend/        # Backend code generation
│   │   │   │   ├── mod.rs
│   │   │   │   └── agent.rs
│   │   │   ├── frontend/       # Frontend code generation
│   │   │   │   ├── mod.rs
│   │   │   │   └── agent.rs
│   │   │   ├── reviewer/       # Code review
│   │   │   │   ├── mod.rs
│   │   │   │   └── agent.rs
│   │   │   ├── planner/        # Task decomposition
│   │   │   │   ├── mod.rs
│   │   │   │   └── agent.rs
│   │   │   └── tester/         # Test generation
│   │   │       ├── mod.rs
│   │   │       └── agent.rs
│   │   │
│   │   └── tests/
│   │       └── ...
│   │
│   └── shared/                 # === SHARED UTILITIES ===
│       │
│       ├── Cargo.toml
│       └── src/
│           ├── lib.rs
│           ├── types/          # Shared types across all crates
│           │   ├── mod.rs
│           │   ├── task.rs
│           │   ├── agent.rs
│           │   ├── event.rs
│           │   └── capability.rs
│           ├── protocol/       # Serialization protocol
│           │   ├── mod.rs
│           │   └── serde.rs
│           └── utils/          # Common utilities
│               ├── mod.rs
│               ├── id_gen.rs
│               └── time.rs
│
├── apps/                       # === EXECUTABLES ===
│   │
│   ├── coordinator/            # Coordinator daemon
│   │   ├── Cargo.toml
│   │   └── src/
│   │       └── main.rs
│   │
│   ├── worker/                 # Worker daemon (for distributed mode)
│   │   ├── Cargo.toml
│   │   └── src/
│   │       └── main.rs
│   │
│   └── cli/                    # CLI interface
│       ├── Cargo.toml
│       └── src/
│           ├── main.rs
│           ├── commands/       # CLI subcommands
│           │   ├── mod.rs
│           │   ├── task.rs
│           │   ├── agent.rs
│           │   ├── status.rs
│           │   └── config.rs
│           └── output/         # Output formatting (table, json)
│               ├── mod.rs
│               └── format.rs
│
├── docs/                       # Documentation
│   ├── README.md
│   ├── vision.md
│   ├── architecture.md
│   ├── agent-model.md
│   ├── ...
│   └── adr/
│       └── ...
│
├── scripts/                    # Development scripts
│   ├── setup.sh
│   └── ci.sh
│
└── tests/                      # Integration tests (end-to-end)
    ├── common/
    │   └── mod.rs
    ├── mock_llm.rs
    ├── single_agent.rs
    └── multi_agent.rs
```

## Key Design Rules

### 1. `core` Has Zero Dependencies on Other Crates

The core runtime crate (`crates/core`) must not depend on:
- `crates/infrastructure` (plug in implementations at the app level)
- `crates/agents` (agents are plugins, not core)
- `crates/semantic` (semantic indexing is optional enhancement, not core)
- Any LLM SDK

The core only depends on `shared/types` for common type definitions.

### 2. Role vs. Runtime Separation

```
core/agent/     = "how agents work" (lifecycle, mailbox, state)
agents/backend/ = "what this agent does" (business logic)

agents/ depends on core/agent/
core/agent/ does NOT depend on agents/
```

This is the OS kernel / user-space process analogy — the kernel doesn't know what user-space programs do.

### 3. Single-Process First

In Phase 1-3, everything runs in a single process:

```
Apps:
  coordinator/   → main binary
  cli/           → same binary, different mode

Crates linked: core, infrastructure (memory queue, mock LLM, SQLite)
```

In Phase 5, split into separate processes:

```
coordinator/   → separate daemon process
worker/        → separate daemon process (can run on other machines)
cli/           → connects to coordinator via gRPC/NATS
```

### 4. Feature Flags for Backend Selection

```toml
[features]
default = ["storage-sqlite", "queue-memory", "llm-mock"]
storage-postgres = ["dep:sqlx-postgres"]
queue-nats = ["dep:nats"]
llm-openai = ["dep:async-openai"]
llm-anthropic = ["dep:anthropic-sdk-rust"]
llm-gemini = ["dep:reqwest"]
llm-opencode = ["dep:reqwest"]
sandbox-container = ["dep:bollard"]
```

## Crate Dependency Direction

```
shared/types  (no deps on other crates)
    ↑
    │
core/  (depends on shared/types)
    ↑
    │
semantic/  (depends on shared/types)
    ↑
    │
infrastructure/  (depends on core traits, shared/types)
    ↑
    │
agents/  (depends on core traits, shared/types)
    ↑
    │
apps/  (depends on everything, wires it together)
```

## Dependencies (Cargo.toml)

```toml
[workspace.dependencies]
# Runtime
tokio = { version = "1", features = ["full"] }
async-trait = "0.1"

# Serialization
serde = { version = "1", features = ["derive"] }
serde_json = "1"

# IDs
uuid = { version = "1", features = ["v7", "serde"] }

# Error handling
thiserror = "2"
anyhow = "1"

# Async
futures = "0.3"
tokio-stream = "0.1"

# Repository
git2 = "0.19"      # or: gix = "0.60" (gitoxide)

# Parsing
tree-sitter = "0.23"

# Storage
sqlx = { version = "0.8", features = ["sqlite", "runtime-tokio"] }

# (Phase 5 additions)
# nats = "0.25"
# sqlx = { features = ["postgres"] }
# tonic = "0.12"    # gRPC
```
