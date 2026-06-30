---
title: Project Structure
tags: [project, structure, crates, layout, organization]
related: [../architecture/architecture.md, ../architecture/configuration.md]
glossary: [Project Structure, Crate Layout, Dependency Direction, Feature Flag, Role vs Runtime]
priority: required
reading_order: 0
---

# Project Structure

## Recommended Crate Layout

The project follows the principle that **"role" and "runtime" must be separated** — the core runtime is like an OS kernel, and agents are user-space processes that run on top of it.

```
kxai/
│
├── Cargo.toml                  # Workspace root
├── Cargo.lock
├── rust-toolchain.toml         # Rust version pinning
│
├── crates/
│   │
│   ├── core/                   # === RUNTIME KERNEL ===
│   │   │                       # No AI dependency. Deterministic. Pluggable.
│   │   │
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── agent.rs        # Agent trait, lifecycle, mailbox
│   │       ├── task.rs         # Task model, state machine, DAG
│   │       ├── event.rs        # Event bus, patterns, sourcing
│   │       ├── message.rs      # Inter-agent message protocol
│   │       ├── memory.rs       # Memory layers
│   │       ├── scheduler.rs    # Task scheduling, priority aging
│   │       ├── runtime.rs      # Agent runtime, coordination
│   │       ├── validation.rs   # Validation pipeline trait
│   │       └── workflow.rs     # Workflow driver trait
│   │
│   ├── infrastructure/         # === PLUGGABLE BACKENDS ===
│   │   │                       # Implementations of core traits
│   │   │
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── fs_repo/        # Filesystem-backed repository
│   │       │   ├── mod.rs          # Struct + constructor + resolve
│   │       │   ├── repository_impl.rs  # Repository trait impl
│   │       │   └── tests.rs        # Integration tests
│   │       ├── repository.rs   # Repository trait + mock
│   │       ├── llm/            # LLM adapter implementations (SamplingBackend trait)
│   │       │   ├── mod.rs      # SamplingBackend trait, Conversation, Response
│   │       │   ├── mock.rs
│   │       │   ├── openai_compat.rs
│   │       │   ├── anthropic.rs
│   │       │   ├── gemini.rs
│   │       │   └── opencode.rs
│   │       ├── validation.rs   # Command validation pipeline
│   │       └── workflow.rs     # Workflow driver impls
│   │
│   ├── semantic/               # === CODE UNDERSTANDING ===
│   │   │                       # Deterministic, no AI involvement
│   │   │
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── parser.rs       # AST parser stubs
│   │       ├── symbols.rs      # Symbol table
│   │       ├── graph.rs        # Code graphs (dependency, call, ownership)
│   │       └── indexing.rs     # Semantic index + impact analysis
│   │
│   ├── agents/                 # === BUILT-IN AGENTS ===
│   │   │                       # Plugin-like, run on core runtime
│   │   │
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs          # Agent exports
│   │       ├── coordinator.rs  # CoordinatorAgent for multi-file tasks
│   │       ├── factory.rs      # AppBehaviorFactory (shared)
│   │       └── worker/         # WorkerAgent prompt/context/tools/events/output
│   │
│   ├── client/                 # === DAEMON CLIENT ===
│   │   │
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── client.rs       # DaemonClient + EventStream
│   │       ├── discovery.rs    # Port file discovery
│   │       └── transport.rs    # Frame I/O
│   │
│   └── shared/                 # === SHARED TYPES ===
│       │
│       ├── Cargo.toml
│       └── src/
│           ├── lib.rs
│           ├── id.rs
│           ├── task.rs
│           ├── agent.rs
│           ├── protocol.rs
│           ├── event.rs
│           ├── error.rs
│           └── capability.rs
│
├── apps/                       # === EXECUTABLES ===
│   │
│   ├── kxaid/                  # Daemon (TCP + HTTP)
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── main.rs
│   │       ├── config.rs
│   │       ├── handler.rs      # TCP dispatch
│   │       ├── http.rs         # Axum REST + SSE
│   │       └── subscriber.rs   # Event subscriber registry
│   │
│   ├── cli/                    # CLI interface
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── main.rs
│   │       ├── commands/
│   │       │   ├── mod.rs
│   │       │   ├── init.rs     # Runtime + brain initialization
│   │       │   ├── task.rs
│   │       │   ├── agent.rs
│   │       │   ├── status.rs
│   │       │   ├── start.rs
│   │       │   ├── trace.rs
│   │       │   └── config.rs
│   │       └── output/
│   │           ├── mod.rs
│   │           └── format.rs   # print_table only
│   │
│   ├── tui/                    # TUI dashboard (ratatui)
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── main.rs
│   │       ├── app.rs
│   │       └── ui.rs
│   │
│   └── gui/                    # GUI (gpui, macOS/Linux only)
│       ├── Cargo.toml
│       └── src/
│           ├── main.rs
│           ├── app.rs
│           ├── views.rs
│           └── theme.rs
│
├── docs/                       # Documentation
│   ├── ../vision/vision.md
│   ├── ...
│   └── adr/
│       └── ...
│
└── dev/                        # Dev tracking
    ├── progress.md
    ├── status.md
    └── tasks.md
```

## Key Design Rules

### 1. `core` Has Zero Dependencies on Other Crates

The core runtime crate (`crates/core`) must not depend on:
- `crates/infrastructure` (plug in implementations at the app level)
- `crates/agents` (agents are plugins, not core)
- `crates/semantic` (semantic indexing is optional enhancement, not core)
- Any LLM SDK

The core only depends on `kxai-shared` for common type definitions.

### 2. Role vs. Runtime Separation

```
core/src/agent.rs     = "how agents work" (lifecycle, mailbox, state)
agents/src/lib.rs     = "what this agent does" (business logic)

agents/ depends on core/agent
core/ does NOT depend on agents/
```

This is the OS kernel / user-space process analogy — the kernel doesn't know what user-space programs do.

### 3. Single-Process First

In Phase 1-3, everything runs in a single process:

```
Apps:
  kxaid/   → daemon (TCP + HTTP)
  cli/     → CLI tool (connects to daemon or runs self-contained)
  tui/     → TUI dashboard (connects to daemon)

Crates linked: core, infrastructure, agents, shared, client
```

In Phase 5+, split into distributed processes:

```
kxaid/   → daemon process (per project)
worker/  → worker processes (can run on other machines, future)
cli/     → connects to daemon via TCP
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
kxai-shared  (no deps on other workspace crates)
    ↑
    ├──────────────┐
core/             client/  (depends on shared only)
    ↑
    │
semantic/  (depends on shared)
    ↑
    │
infrastructure/  (depends on core + shared)
    ↑
    │
agents/  (depends on core + infrastructure + shared)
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
