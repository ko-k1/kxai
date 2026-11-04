# koteli — AI Orchestration Cluster

**AI is cognition, not infrastructure.**

koteli is an AI orchestration platform — a single-process runtime where you **talk to AI naturally** through chat, and AI decomposes your intent into orchestrated agent tasks behind the scenes. Agent activity is emitted as graph events and rendered live in the TUI node graph (web/GUI graph renderers are planned work).

Core principle: **deterministic parts belong to the system, non-deterministic parts go to AI.** The runtime owns automation, scheduling, state, and event routing; AI owns semantic reasoning, planning, research, code generation, analysis, and creative work — any knowledge task, not just software development.

## Quick Start

```bash
# Build everything except the GUI (on Linux it needs windowing libraries: docs/operations/self-contained.md#gui-on-linux)
cargo build --workspace --exclude koteli-gui

# Run the daemon (TCP :42137, loopback HTTP dashboard :42138 by default;
# override with --port / --http-port)
cargo run -p kotelid

# Start a chat session — the default entry point (mock provider, fully offline)
cargo run -p koteli-cli
# → `chat --provider <name>` or .koteli/koteli.toml selects a real LLM.

# Or explicitly: cargo run -p koteli-cli -- chat

# Tasks come from agents: ask a chat in the TUI (`cargo run -p koteli`),
# and its agent delegates the work. Watch and control them from the CLI:
cargo run -p koteli-cli -- task list

# From a script: one chat turn in the running daemon (--yes allows delegation)
cargo run -p koteli-cli -- ask --yes "add input validation to src/parse.rs"

# Machine-readable output (trace and log use NDJSON; chat/start are text-only)
cargo run -p koteli-cli -- --output json status

# Terminal dashboard: task list, chat, and node graph
cargo run -p koteli
```

Project state lives under `.koteli/`: `koteli.toml` (config), `daemon.json`
(atomically replaced endpoint record), `store/` (content-addressed
repository data), `session/` (versioned TUI sessions). A user-wide endpoint
record may also be published for out-of-project discovery; see
[Self-Contained](docs/operations/self-contained.md#local-state).

CLI exit statuses are stable: `0` success, `1` internal, `2` invalid input,
`3` unavailable daemon/stream, `4` unsupported operation, `5`
operation/task failure. Errors go to stderr; stdout stays parseable. Details:
[0.1.0 compatibility migration
guide](docs/migrations/phase-12-compatibility-release.md).

## Architecture Overview

```
                     ┌──────────────┐
                     │   kotelid    │  ← TCP listener (:42137) + loopback HTTP server
                     │  (daemon)    │
                     └──────┬───────┘
                            │ TCP (length-prefixed JSON frames)
               ┌────────────┼──────────────┐
               ▼            ▼              ▼
         ┌──────────┐ ┌──────────┐ ┌──────────────┐
         │ koteli   │ │ koteli   │ │ koteli-gui   │
         │ (CLI)    │ │ (TUI)    │ │ (GUI, gpui)  │
         └──────────┘ └──────────┘ └──────────────┘

         HTTP clients → kotelid :42138 → SPA dashboard + REST API + SSE event stream
```

## Design Pillars

- **Chat-first, task-internal** — You talk to AI naturally; tasks are internal: AI decomposes intent into agent work.
- **System-first, AI-assisted** — The runtime is a deterministic state machine. AI runs on top.
- **Event-driven actor model** — Agents are stateful actors communicating via message passing over an event bus.
- **Live orchestration visualization** — Agent node events expose thinking, tool calls, and output in the TUI graph; browser/GUI graphs are future work.
- **Any knowledge work** — Research, OSINT, writing, analysis, design — not just code.
- **Capability security** — Agent-facing paths pass a Git-compatible `.agentignore` boundary; commands run on transactional materializations with confirmation for unknown/escaping behavior and optional OCI isolation.
- **Failure-premise design** — Timeouts, retries, rollbacks, and validation gates are built in from day one.

## Stack

- **Core Runtime**: Rust, Tokio, Serde
- **Agent Model**: Actor-based via Tokio channels
- **Package boundaries**: provider-neutral ports in `koteli-core`, daemon framing
  in `koteli-protocol`, concrete adapters in `koteli-infrastructure`, cross-layer
  composition in `koteli-application`
- **LLM Integration**: OpenAI-compatible, Anthropic/Claude, Google Gemini, OpenCode Zen, and other presets (pluggable and optional — the `mock` selector uses deterministic `OfflineBackend`)
- **Storage**: Content-addressed blob store (blake3) or in-memory

## Self-Contained

koteli runs **offline without an external service** on the mock provider. The
real project is the default repository; volatile in-memory mode is explicit.
Remote providers need their endpoint and credentials. Shell-enabled profiles
default to transactional host materialization: known project commands run
directly, unknown/escaping commands require confirmation; Docker/Podman is an
optional hardened mode.

| Requirement | Status |
|-------------|--------|
| Environment variables | None — `cargo build --workspace --exclude koteli-gui` works as-is |
| Native libraries | None linked — the entire workspace is pure Rust |
| External databases | None — runtime state is in-memory or on-filesystem (`.koteli/store/`) |
| External message queues | None — event bus uses in-process Tokio broadcast channels |
| External LLM APIs | Optional in mock mode; real providers are pluggable |
| Runtime `cargo` dependency | Required for enabled hard Cargo validation checks on a filesystem repository |
| Config file | Optional for offline defaults; `.koteli/koteli.toml` and `.koteli/agents.toml` for provider/profile settings |
| Platform support | Core/CLI/TUI are cross-platform; the GUI runs on Windows and on Linux (Wayland or X11); on Linux, `nix develop` (or direnv) provides its system libraries |

`cargo test` needs no credentials, external service, or running daemon: tests
own their temporary stores, homes, and loopback fixtures
([test isolation](docs/operations/self-contained.md#test-isolation)), and the
ignored ConPTY acceptance suite starts its own isolated daemon
([testing strategy](docs/quality/testing-strategy.md#continuous-integration)).

## For AI Agents

- [AGENTS.md](AGENTS.md) — project summary, hard rules, main commands, and the routing into [`.agents/`](.agents/README.md): rules, skills (plan, verify with the full gate, debug, refactor, review, docs), and reference facts. Follow it.
- [Document Manifest](docs/document-manifest.md) — required format when creating or modifying docs.
- [Documentation Index](docs/INDEX.md) — machine-parseable manifest of every doc.
- [Glossary](docs/glossary.md) — terminology; entries marked Design/Future are not capability claims.

## Documentation

| Document | Description |
|----------|-------------|
| [Vision](docs/vision/vision.md) | Core philosophy and design principles |
| [Architecture](docs/architecture/architecture.md) | System structure and layer boundaries |
| [Agent Model](docs/agents/agent-model.md) | Agent lifecycle, capabilities, communication (general design; code worker is Current) |
| [Worker Agent](docs/agents/worker-agent.md) | Implemented file-scoped worker/coordinator behavior |
| [Conversational Agent](docs/agents/conversational-agent.md) | CLI/TUI chat loop, tools, authorization boundaries |
| [Event System](docs/core/event-system.md) | Event types, bus, bounded journal, subscriptions |
| [MCP Architecture](docs/mcp/architecture.md) | Future protocol layer for MCP tools, resources, sampling, and distributed nodes |
| [Task System](docs/core/task-system.md) | Task model, state machine, dependency graph |
| [Memory Model](docs/agents/memory-model.md) | Multi-layer memory hierarchy (Future design) |
| [Consistency Model](docs/core/consistency-model.md) | File-level consistency and transactions (semantic locking is Future) |
| [Workflow](docs/core/workflow.md) | End-to-end execution flow |
| [Repository Model](docs/core/repository-model.md) | Source control abstraction |
| [Roadmap](docs/vision/roadmap.md) | Implementation phases and milestones |
| [Configuration](docs/architecture/configuration.md) | Config file, env vars, CLI flags, validation |
| [Error Handling](docs/quality/error-handling.md) | Error type hierarchy, propagation, recovery strategies |
| [Glossary](docs/glossary.md) | Complete terminology reference |
| [Node Graph](docs/operations/node-graph.md) | Live agent orchestration visualization (TUI Current; web/GUI Future) |
| [Model Router](docs/operations/model-router.md) | Planned cost-aware model selection and escalation |
| [Scheduler](docs/core/scheduler.md) | Task graph processing, resource allocation |
| [Security Model](docs/core/security-model.md) | Capability security, isolation limits, prompt injection stance |
| [Failure Mode](docs/quality/failure-mode.md) | Failure catalog, detection, recovery |
| [Observability](docs/operations/observability.md) | Current telemetry plus Future observability design |
| [Semantic Indexing](docs/operations/semantic-indexing.md) | Code understanding design (experimental contracts, no analysis yet) |
| [Knowledge Compression](docs/operations/knowledge-compression.md) | Context reduction design for AI invocations |
| [Smart Compaction](docs/architecture/smart-compaction.md) | Chat `/compact` behavior and session persistence |
| [Testing Strategy](docs/quality/testing-strategy.md) | Mock-first, multi-level testing |
| [Project Manager](docs/operations/project-manager.md) | Agent workflow conventions: decomposition, handoff, escalation |
| [Coding Restrictions](docs/quality/coding-restriction.md) | Agent scope, budgets, gates, forbidden patterns |
| [Interaction Model](docs/agents/interaction-model.md) | CLI, TUI, GUI, web dashboard, TCP/HTTP API |
| [Project Structure](docs/architecture/project-structure.md) | Crate layout and dependency rules |
| [Generated Dependency Graph](docs/generated/crate-dependencies.md) | Current direct workspace dependencies from `cargo metadata` |
| [Phase 0/12 Release Evidence](docs/quality/phase-12-performance-baseline.md) | Baseline/current benchmarks, binaries, memory, coverage, and reproduction |
| [0.1.0 Compatibility Migration](docs/migrations/phase-12-compatibility-release.md) | Consolidated Rust API, runtime, validation, protocol, endpoint, config, and session migration |
| [Self-Contained](docs/operations/self-contained.md) | Zero-external-dependency design, build/runtime/platform isolation |
| [Future Directions](docs/vision/future-directions.md) | Self-improving scheduler, negotiation protocol, CRDT, recursive agents |
| [Document Manifest](docs/document-manifest.md) | How to write docs for LLM consumption (format, template, one-file rule) |

### Architecture Decision Records (ADR)

| Document | Description |
|----------|-------------|
| [ADR-0001](docs/adr/0001-event-driven-runtime.md) | Event-driven architecture |
| [ADR-0002](docs/adr/0002-actor-model.md) | Actor model for agents |
| [ADR-0003](docs/adr/0003-semantic-locking.md) | Semantic locking over file-level locking (deferred) |
| [ADR-0004](docs/adr/0004-conversational-agent.md) | Conversational agent with tool use |
| [ADR-0005](docs/adr/0005-daemon-owned-agent-loop.md) | Daemon-owned agent loop and tool execution |
