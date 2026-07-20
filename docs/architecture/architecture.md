---
title: Architecture
tags: [core, system-structure, daemon, client]
related: [../vision/vision.md, ../core/event-system.md, ../architecture/project-structure.md, ../agents/conversational-agent.md]
glossary: [Daemon, DaemonClient, Event Bus, Runtime, Scheduler, Repository, SamplingBackend]
priority: required
reading_order: 2
---

# Architecture

## High-Level Structure

kxai is a **single-process daemon** (`kxaid`) that serves multiple consumer clients over TCP and HTTP.

```
                    ┌──────────────┐
                    │   kxaid      │  ← TCP listener (:42137) + optional HTTP server (:42138)
                    │  (daemon)    │
                    └──────┬───────┘
                           │ TCP (length-prefixed JSON frames)
              ┌────────────┼──────────────┐
              ▼            ▼              ▼
        ┌──────────┐ ┌──────────┐ ┌──────────────┐
        │ kxai     │ │ kxai-tui │ │ kxai-gui     │
        │ (CLI)    │ │ (TUI)    │ │ (GUI, gpui)  │
        └──────────┘ └──────────┘ └──────────────┘

        HTTP clients → kxaid :42138 → SPA dashboard + REST API + SSE event stream
```

The daemon owns all system state. Clients are stateless — they connect, send requests as JSON frames over a persistent TCP connection, and receive responses. The HTTP server provides a browser-accessible SPA dashboard and a REST/SSE API for integration.

## Component Breakdown

### Daemon (`kxaid`)

The daemon process starts a Tokio-based async runtime that hosts all core components:

| Component | File | Responsibility |
|-----------|------|---------------|
| **Runtime** | `crates/core/src/runtime.rs` | Task lifecycle, command dispatch (submit, cancel, retry, shutdown) |
| **EventBus** | `crates/core/src/event.rs` | In-process publish/subscribe via Tokio broadcast channels. Append-only event log |
| **Scheduler** | `crates/core/src/scheduler.rs` | Priority queue, worker allocation, concurrency limits. Tracks queued (pending/runnable) tasks |
| **TCP Handler** | `apps/kxaid/src/handler.rs` | Length-prefixed JSON frame dispatch. Methods: submit_task, list_tasks, get_task, cancel_task, retry_task, list_agents, subscribe_events |
| **HTTP Server** | `apps/kxaid/src/http.rs` | Axum-based REST API + SSE event stream + SPA dashboard |
| **SubscriberRegistry** | `apps/kxaid/src/subscriber.rs` | Manages TCP subscriber connections, fans out EventBus events |
| **Config** | `apps/kxaid/src/config.rs` | Reads `.kxai/kxai.toml` at project root. All fields optional, CLI flags override |

### Task System

Tasks are the fundamental unit of work. Defined in `crates/shared/src/task.rs`:

- **States**: Pending → Queued → Running → Passed/Merged or Failed/Retry
- **Kinds**: Implement, Fix, Refactor, Review, Test
- **Budget**: token, time, and retry limits per task
- **Dependencies**: optional task ID list for DAG ordering
- **Context refs**: file-scoped Read/ReadWrite targets

Tasks are submitted via `RuntimeCommand::SubmitTask`, cancelled via `RuntimeCommand::CancelTask`. The scheduler maintains a priority queue and dispatches tasks to workers.

### Event Bus

In-process publish/subscribe using Tokio `broadcast` channels. Events are:

1. Published to all subscribers (TCP clients, HTTP SSE streams, internal listeners)
2. Stored in an append-only event log

Events carry causality via parent event IDs. See [`../core/event-system.md`](../core/event-system.md).

### Repository Abstraction

`Repository` trait (defined in `crates/infrastructure/src/repository.rs`) provides:

- `read_file`, `write_file`, `delete_file` — file content operations
- `snapshot`, `apply`, `commit`, `rollback` — atomic state transitions
- `file_exists`, `list_files` — filesystem queries

Two implementations:
- **`MockRepository`** — in-memory, used when no `--repo-path` is given (default)
- **`FilesystemRepository`** — real filesystem with content-addressed blob storage (Blake3), tree hashing, atomic snapshots. Uses `ContentStore` + `TreeStore` + `SnapshotStore` internally

The repository is optionally wrapped in a `CapabilityEnforcer` that checks `ResourcePattern` + `Action` before delegating to the inner repository.

### LLM Backends

`SamplingBackend` trait (defined in `crates/infrastructure/src/llm/mod.rs`) abstracts LLM invocation:

| Backend | Crate | Notes |
|---------|-------|-------|
| MockBackend | infrastructure | Returns deterministic responses, ~8ms per call |
| AnthropicBackend | infrastructure | Claude models, native `tool_use` |
| GeminiBackend | infrastructure | Google models, native `functionCall` |
| OpenAiCompatibleBackend | infrastructure | OpenAI, DeepSeek, Groq, LM Studio, Ollama, OpenRouter, etc. |
| OpencodeBackend | infrastructure | kxai's opencode provider |

Provider presets define per-provider defaults (base URL, model name, env var for API key). Task execution uses the configured `SamplingBackend` through `WorkerAgent`; `MockBackend` remains the default offline provider when mock is selected.

### Conversational Agent

An interactive REPL loop that lets users drive the system through natural language with tool-use capability. Runs alongside the batch-task pipeline.

```
User ──► CLI/TUI Chat ──► ConversationalAgent ──► SamplingBackend ──► LLM
                            │ (Tool loop: ReAct pattern)
                            │
                            ├── search_files
                            ├── grep_code
                            ├── read_file
                            ├── write_file (☐ confirm)
                            ├── run_command (☐ confirm)
                            └── run_agent_task (child task via Runtime)

```

See [`../agents/conversational-agent.md`](../agents/conversational-agent.md) for the full architecture.

### Consumer Clients

| Client | Crate | Description |
|--------|-------|-------------|
| **kxai** (CLI) | `apps/cli/` | `kxai task create`, `list`, `cancel`, `retry`, `status`. Also `kxai chat` (interactive), `kxai start` (daemon mode), `kxai config show/validate`, `trace`, `log`, `metrics`, `status`. Self-contained or `--connect` for daemon |
| **kxai-tui** (TUI) | `apps/tui/` | Terminal dashboard using Ratatui. Task list + detail view + event log + chat mode + node graph. Connects to daemon via auto-discovered port. Keyboard navigation: j/k, Enter, Esc, r, c, t, q |
| **kxai-gui** (GUI) | `apps/gui/` | Gpui-based desktop app (macOS/Linux only). Structurally complete but blocked on GPU deps |

Daemon-backed clients use `kxai-client::DaemonClient` for TCP transport, auto-discovery of `.kxai/daemon.json`, and request/response framing.

## Crate Architecture

```
kxai-shared          — protocol types, IDs, event types, task struct, serialization
    ↑
kxai-core            — Runtime, EventBus, Scheduler, task lifecycle, ValidationPipeline
    ↑
kxai-client          — DaemonClient, EventStream, transport framing
    ↑
kxai-infrastructure  — Repository (Mock + Filesystem), LLM backends (SamplingBackend),
│                      sandbox config, validation pipeline, capability enforcement
kxai-semantic        — tree-sitter parser stubs (not yet integrated)
    ↑
kxai-agents          — BehaviorFactory, AppBehaviorFactory, WorkerAgent wiring
    ↑
apps/{cli, tui, gui, kxaid}  — Consumer apps
```

Dependency direction is strict: each layer depends only on the layers below it. See [`project-structure.md`](project-structure.md) for details.

## Key Architecture Decisions

1. **Single-process daemon** — All state lives in one process. Clients are stateless shells. This avoids distributed-system complexity while the core is still evolving.

2. **TCP for control, HTTP for visibility** — CLI/TUI use a persistent TCP connection with length-prefixed JSON. HTTP is optional and provides REST/SSE for browser dashboards and external integration.

3. **SamplingBackend task execution** — `WorkerAgent` invokes the configured `SamplingBackend`; `MockBackend` keeps the default path deterministic and offline, while real providers are available when configured.

4. **Event-driven internals** — Components communicate via the `EventBus` (Tokio broadcast). This enables loose coupling: subscribers, HTTP SSE streams, and internal listeners all consume the same event stream.

5. **Optional real repository** — With no `--repo-path`, the daemon uses an in-memory mock repository for testing. With a path, it uses `FilesystemRepository` with verified content-addressed storage, transactional commit/rollback, and per-worker write isolation. Stable snapshot reads are not yet implemented.

## Decision Summary

| Decision | Choice | Rationale |
|----------|--------|-----------|
| Process model | Single daemon, stateless clients | Avoid distributed complexity during core evolution |
| IPC protocol | TCP length-prefixed JSON | Simple, debuggable, language-agnostic |
| HTTP server | Optional Axum (REST + SSE + SPA) | Browser visibility without adding complexity to default path |
| Event transport | Tokio broadcast channels | Simple, in-process, sufficient for single-process architecture |
| LLM abstraction | SamplingBackend trait | Testable core, swappable backends |
| Repository | Content-addressed Blobs + Trees | Dedup, crash-safe atomic writes, rollback support |
| Task execution | WorkerAgent via configured SamplingBackend | Mock provider is deterministic/offline; real providers run through the same worker path |

## Notable Absences (Design Phase)

The following components are described in the vision but not yet implemented:

| Component | Status | Notes |
|-----------|--------|-------|
| Agent hierarchy (Root → Lead → Worker) | 🟡 partial | `WorkerAgent` handles single-file tasks; `CoordinatorAgent` delegates multi-file tasks. Root/Lead/Reviewer roles remain design |
| Persistent storage (SQLite/PostgreSQL) | ⬜ design | Runtime maps are in-memory; optional filesystem repository data lives under `.kxai/store/` |
| NATS event bus / distributed workers | ⬜ design | Phase 5 |
| Semantic indexing (tree-sitter) | 🔴 stub | `kxai-semantic` crate has parser/symbol/graph stubs only |
| Sandbox worker isolation | ⬜ design | In-memory snapshots work; git worktree/container not built |

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Vision](../vision/vision.md) | The philosophy this architecture realizes |
| [Event System](../core/event-system.md) | The event bus implementation |
| [Conversational Agent](../agents/conversational-agent.md) | Interactive LLM REPL with tool-use |
| [Project Structure](../architecture/project-structure.md) | How this architecture maps to Rust crates |
| [Configuration](../architecture/configuration.md) | Config file format and CLI flags |
| [Glossary](glossary.md) | Terminology used in this document |
| [ADR-0001](adr/0001-event-driven-runtime.md) | Decision record for event-driven architecture |
| [ADR-0002](adr/0002-actor-model.md) | Decision record for actor model |
