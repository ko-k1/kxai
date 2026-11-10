<div align="center">

<img src=".github/assets/banner.svg" alt="koteli — AI is cognition, not infrastructure" width="100%">

[![License](https://img.shields.io/badge/license-MIT-9c73d9?style=for-the-badge&labelColor=000000)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-2024_edition-9c73d9?style=for-the-badge&labelColor=000000&logo=rust&logoColor=white)](rust-toolchain.toml)
[![Version](https://img.shields.io/badge/version-0.1.0-9c73d9?style=for-the-badge&labelColor=000000)](CHANGELOG.md)
[![Platform](https://img.shields.io/badge/platform-linux_|_macOS_|_windows-9c73d9?style=for-the-badge&labelColor=000000)](docs/operations/self-contained.md)
[![LLM](https://img.shields.io/badge/LLM-offline_mock_by_default-9c73d9?style=for-the-badge&labelColor=000000)](#self-contained)

[Quick Start](#quick-start) · [Architecture](#architecture) · [Docs](docs/INDEX.md) · [Roadmap](docs/vision/roadmap.md) · [Contributing](CONTRIBUTING.md)

<img src=".github/assets/demo.gif" alt="The koteli TUI on the offline mock provider: a chat turn, then the live agent node graph" width="90%">

</div>

koteli is a single-process Rust AI orchestration runtime. You **talk to AI in chat**,
and AI decomposes your intent into orchestrated agent tasks behind the scenes. Agent
activity is emitted as graph events and rendered live in the TUI node graph; web and
GUI graph renderers are planned work.

> [!IMPORTANT]
> **Deterministic parts belong to the system; non-deterministic parts go to AI.**
> The runtime owns automation, scheduling, state, and event routing. AI owns reasoning,
> planning, research, code generation, analysis, and creative work: any knowledge
> task, not just software development.

## Quick Start

```bash
# Build everything except the GUI (on Linux it needs windowing libraries:
# docs/operations/self-contained.md#gui-on-linux)
cargo build --workspace --exclude koteli-gui

# Run the daemon (TCP :42137, loopback HTTP dashboard :42138; override with --port / --http-port)
cargo run -p kotelid

# Chat: the default entry point (mock provider, fully offline).
# `chat --provider <name>` or .koteli/koteli.toml selects a real LLM.
cargo run -p koteli-cli

# Terminal dashboard: task list, chat, and node graph
cargo run -p koteli
```

<details>
<summary>More commands, local state, and exit statuses</summary>

```bash
cargo run -p koteli-cli -- chat                    # explicit chat subcommand
cargo run -p koteli-cli -- task list               # tasks come from agents; watch and control them
cargo run -p koteli-cli -- ask --yes "add input validation to src/parse.rs"  # one scripted turn (--yes allows delegation)
cargo run -p koteli-cli -- --output json status    # machine-readable (trace and log use NDJSON; chat/start are text-only)
```

Project state lives under `.koteli/`: `koteli.toml` (config), `daemon.json`
(atomically replaced endpoint record), `store/` (content-addressed repository data),
and `session/` (versioned TUI sessions). A user-wide endpoint record may also be
published for out-of-project discovery; see
[Self-Contained](docs/operations/self-contained.md#local-state).

CLI exit statuses are stable: `0` success, `1` internal, `2` invalid input, `3`
unavailable daemon/stream, `4` unsupported operation, `5` operation/task failure.
Errors go to stderr; stdout stays parseable. Details:
[0.1.0 compatibility migration guide](docs/migrations/phase-12-compatibility-release.md).

</details>

## Architecture

```mermaid
flowchart LR
    CLI["koteli-cli"] & TUI["koteli (TUI)"] & GUI["koteli-gui (gpui)"] -->|"TCP :42137<br/>length-prefixed JSON"| D
    HTTP["HTTP clients"] -->|"loopback :42138<br/>SPA · REST · SSE"| D
    subgraph D ["kotelid"]
        BUS(("event bus")) <--> AGENTS["agents<br/>(Tokio actors)"]
        AGENTS --> STORE[("blake3 store")]
    end
    AGENTS -.->|optional| LLM["LLM providers"]
```

| Layer | Implementation |
|---|---|
| Runtime | Rust, Tokio, Serde; agents are actors on Tokio channels |
| Packages | Provider-neutral ports in `koteli-core`, daemon framing in `koteli-protocol`, adapters in `koteli-infrastructure`, composition in `koteli-application` |
| LLMs | OpenAI-compatible, Anthropic/Claude, Google Gemini, OpenCode Zen, and other presets; the `mock` selector uses the deterministic `OfflineBackend` |
| Storage | Content-addressed blob store (blake3) or in-memory |
| Security | Agent paths pass a Git-compatible `.agentignore` boundary; commands run on transactional materializations, unknown or escaping ones need confirmation, OCI isolation is optional |

## Self-Contained

koteli runs offline with no external service on the mock provider. The real project
is the default repository; volatile in-memory mode is explicit. Remote providers need
their endpoint and credentials. Shell-enabled profiles default to transactional host
materialization; Docker/Podman is an optional hardened mode.

| Requirement | Status |
|-------------|--------|
| Environment variables | None: `cargo build --workspace --exclude koteli-gui` works as-is |
| Native libraries | None linked: the workspace is pure Rust |
| External databases / queues | None: state is in-memory or in `.koteli/store/`; the event bus is in-process Tokio broadcast channels |
| External LLM APIs | Optional in mock mode; real providers are pluggable |
| Runtime `cargo` | Required for enabled hard Cargo validation checks on a filesystem repository |
| Config file | Optional offline; `.koteli/koteli.toml` and `.koteli/agents.toml` for provider/profile settings |
| Platforms | Core/CLI/TUI are cross-platform; the GUI runs on Windows and Linux (Wayland or X11), where `nix develop` (or direnv) provides its system libraries |

`cargo test` needs no credentials, external service, or running daemon
([test isolation](docs/operations/self-contained.md#test-isolation)); the ignored
ConPTY acceptance suite starts its own isolated daemon
([testing strategy](docs/quality/testing-strategy.md#continuous-integration)).

## Documentation

[`docs/`](docs/INDEX.md) is the architecture source of truth; trust each page's
`Status` line, since many pages describe Future work. AI agents start at
[AGENTS.md](AGENTS.md), which routes into [`.agents/`](.agents/README.md); docs follow
the [Document Manifest](docs/document-manifest.md), and the [Glossary](docs/glossary.md)
defines terms (Design/Future entries are not capability claims).

<details>
<summary>All documents</summary>

| Document | Description |
|----------|-------------|
| [Vision](docs/vision/vision.md) | Core philosophy and design principles |
| [Architecture](docs/architecture/architecture.md) | System structure and layer boundaries |
| [Project Structure](docs/architecture/project-structure.md) | Crate layout and dependency rules |
| [Generated Dependency Graph](docs/generated/crate-dependencies.md) | Direct workspace dependencies from `cargo metadata` |
| [Configuration](docs/architecture/configuration.md) | Config file, env vars, CLI flags, validation |
| [Smart Compaction](docs/architecture/smart-compaction.md) | Chat `/compact` behavior and session persistence |
| [Agent Model](docs/agents/agent-model.md) | Agent lifecycle, capabilities, communication (code worker is Current) |
| [Worker Agent](docs/agents/worker-agent.md) | File-scoped worker/coordinator behavior |
| [Conversational Agent](docs/agents/conversational-agent.md) | CLI/TUI chat loop, tools, authorization boundaries |
| [Interaction Model](docs/agents/interaction-model.md) | CLI, TUI, GUI, web dashboard, TCP/HTTP API |
| [Memory Model](docs/agents/memory-model.md) | Multi-layer memory hierarchy (Future) |
| [Event System](docs/core/event-system.md) | Event types, bus, bounded journal, subscriptions |
| [Task System](docs/core/task-system.md) | Task model, state machine, dependency graph |
| [Scheduler](docs/core/scheduler.md) | Task graph processing, resource allocation |
| [Workflow](docs/core/workflow.md) | End-to-end execution flow |
| [Consistency Model](docs/core/consistency-model.md) | File-level consistency and transactions (semantic locking is Future) |
| [Repository Model](docs/core/repository-model.md) | Source control abstraction |
| [Security Model](docs/core/security-model.md) | Capability security, isolation limits, prompt injection stance |
| [MCP Architecture](docs/mcp/architecture.md) | MCP tools, resources, sampling, distributed nodes (Future) |
| [Node Graph](docs/operations/node-graph.md) | Live orchestration visualization (TUI Current; web/GUI Future) |
| [Model Router](docs/operations/model-router.md) | Cost-aware model selection and escalation (planned) |
| [Observability](docs/operations/observability.md) | Current telemetry plus Future design |
| [Semantic Indexing](docs/operations/semantic-indexing.md) | Code understanding design (experimental contracts) |
| [Knowledge Compression](docs/operations/knowledge-compression.md) | Context reduction for AI invocations |
| [Project Manager](docs/operations/project-manager.md) | Decomposition, handoff, escalation conventions |
| [Self-Contained](docs/operations/self-contained.md) | Zero-external-dependency design and isolation |
| [Error Handling](docs/quality/error-handling.md) | Error hierarchy, propagation, recovery |
| [Failure Mode](docs/quality/failure-mode.md) | Failure catalog, detection, recovery |
| [Testing Strategy](docs/quality/testing-strategy.md) | Mock-first, multi-level testing |
| [Coding Restrictions](docs/quality/coding-restriction.md) | Agent scope, budgets, gates, forbidden patterns |
| [Phase 0/12 Release Evidence](docs/quality/phase-12-performance-baseline.md) | Benchmarks, binaries, memory, coverage, reproduction |
| [0.1.0 Compatibility Migration](docs/migrations/phase-12-compatibility-release.md) | API, runtime, protocol, endpoint, config, and session migration |
| [Roadmap](docs/vision/roadmap.md) | Implementation phases and milestones |
| [Future Directions](docs/vision/future-directions.md) | Self-improving scheduler, negotiation, CRDT, recursive agents |
| [Documentation Index](docs/INDEX.md) | Machine-parseable manifest of every doc |
| [ADR-0001](docs/adr/0001-event-driven-runtime.md) | Event-driven architecture |
| [ADR-0002](docs/adr/0002-actor-model.md) | Actor model for agents |
| [ADR-0003](docs/adr/0003-semantic-locking.md) | Semantic locking over file-level locking (deferred) |
| [ADR-0004](docs/adr/0004-conversational-agent.md) | Conversational agent with tool use |
| [ADR-0005](docs/adr/0005-daemon-owned-agent-loop.md) | Daemon-owned agent loop and tool execution |

</details>

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).
Help: [SUPPORT.md](SUPPORT.md). Vulnerabilities: [SECURITY.md](SECURITY.md).
Changes: [CHANGELOG.md](CHANGELOG.md). Licensed under [MIT](LICENSE).
