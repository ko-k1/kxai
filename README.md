<div align="center">

<img src=".github/assets/banner.svg" alt="koteli — AI is cognition, not infrastructure" width="100%">

<h3>Talk to AI naturally. koteli turns intent into orchestrated agent work.</h3>

[![CI](https://github.com/ko-k1/kxai/actions/workflows/rust.yml/badge.svg?branch=master)](https://github.com/ko-k1/kxai/actions/workflows/rust.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/rust-2024_edition-orange.svg?logo=rust)](rust-toolchain.toml)
[![Version](https://img.shields.io/badge/version-0.1.0-8957e5.svg)](CHANGELOG.md)
[![Platforms](https://img.shields.io/badge/platform-linux%20%7C%20macOS%20%7C%20windows-lightgrey.svg)](docs/operations/self-contained.md)
[![Offline by default](https://img.shields.io/badge/LLM-offline%20mock%20by%20default-2ea44f.svg)](#self-contained)
[![PRs welcome](https://img.shields.io/badge/PRs-welcome-brightgreen.svg)](CONTRIBUTING.md)

[**Quick Start**](#quick-start) ·
[**Features**](#features) ·
[**Architecture**](#architecture) ·
[**Docs**](docs/INDEX.md) ·
[**Roadmap**](docs/vision/roadmap.md) ·
[**Contributing**](CONTRIBUTING.md)

<br>

<img src=".github/assets/demo.gif" alt="The koteli TUI on the offline mock provider: a chat turn, then the live agent node graph" width="90%">

<sub>The real <code>koteli</code> TUI against a local <code>kotelid</code> on the offline <code>mock</code> provider: a chat turn, then <code>/graph</code>.</sub>

</div>

---

## ✨ What is koteli?

koteli is an **AI orchestration runtime**: a single-process Rust daemon where you
**talk to AI in chat**, and AI breaks your intent down into orchestrated agent tasks
behind the scenes. Agent activity is emitted as graph events and rendered live in
the TUI node graph. Web and GUI graph renderers are planned work.

> [!IMPORTANT]
> **Deterministic parts belong to the system. Non-deterministic parts go to AI.**
> The runtime owns automation, scheduling, state, and event routing. AI owns semantic
> reasoning, planning, research, code generation, analysis, and creative work: any
> knowledge task, not just software development.

<a id="features"></a>

## 🚀 Features

<table>
<tr>
<td width="50%" valign="top">

### 💬 Chat-first, task-internal
You talk; AI decomposes intent into agent work. Tasks come from agents, not from forms.

### ⚙️ System-first, AI-assisted
The runtime is a deterministic state machine, and AI runs on top of it.

### 🎭 Event-driven actor model
Agents are stateful actors that pass messages over an in-process event bus.

### 🕸️ Live orchestration graph
Agent node events expose thinking, tool calls, and output in the TUI graph.

</td>
<td width="50%" valign="top">

### 🧠 Any knowledge work
Research, OSINT, writing, analysis, design, not just code.

### 🛡️ Capability security
Agent-facing paths pass a Git-compatible `.agentignore` boundary. Commands run on transactional materializations, ask for confirmation on unknown or escaping behavior, and can run under optional OCI isolation.

### 🧯 Failure-premise design
Timeouts, retries, rollbacks, and validation gates are built in from day one.

### 🔌 Pluggable LLMs
OpenAI-compatible, Anthropic/Claude, Google Gemini, OpenCode Zen, and more. The default `mock` runs fully offline.

</td>
</tr>
</table>

<a id="quick-start"></a>

## ⚡ Quick Start

> [!TIP]
> No API keys, database, or queue needed: the default `mock` provider runs entirely offline.

```bash
# Build everything except the GUI
# (on Linux the GUI needs windowing libraries: docs/operations/self-contained.md#gui-on-linux)
cargo build --workspace --exclude koteli-gui

# Run the daemon (TCP :42137, loopback HTTP dashboard :42138; override with --port / --http-port)
cargo run -p kotelid

# Start a chat session: the default entry point (mock provider, fully offline)
cargo run -p koteli-cli
# → `chat --provider <name>` or .koteli/koteli.toml selects a real LLM
```

<details>
<summary><b>More ways to drive koteli</b></summary>

```bash
# Explicit chat subcommand
cargo run -p koteli-cli -- chat

# Terminal dashboard: task list, chat, and node graph
cargo run -p koteli

# Tasks come from agents: ask a chat in the TUI and its agent delegates the work.
# Watch and control them from the CLI:
cargo run -p koteli-cli -- task list

# From a script: one chat turn in the running daemon (--yes allows delegation)
cargo run -p koteli-cli -- ask --yes "add input validation to src/parse.rs"

# Machine-readable output (trace and log use NDJSON; chat/start are text-only)
cargo run -p koteli-cli -- --output json status
```

**Local state.** Project state lives under `.koteli/`: `koteli.toml` (config),
`daemon.json` (atomically replaced endpoint record), `store/` (content-addressed
repository data), and `session/` (versioned TUI sessions). koteli may also publish
a user-wide endpoint record for out-of-project discovery; see
[Self-Contained](docs/operations/self-contained.md#local-state).

**Exit statuses.** CLI exit statuses are stable: `0` success, `1` internal,
`2` invalid input, `3` unavailable daemon/stream, `4` unsupported operation,
`5` operation/task failure. Errors go to stderr; stdout stays parseable. Details:
[0.1.0 compatibility migration guide](docs/migrations/phase-12-compatibility-release.md).

</details>

<a id="architecture"></a>

## 🏗️ Architecture

```mermaid
flowchart TB
    subgraph clients [Clients]
        CLI["koteli-cli<br/>(CLI)"]
        TUI["koteli<br/>(TUI)"]
        GUI["koteli-gui<br/>(GUI, gpui)"]
        HTTP["HTTP clients"]
    end

    subgraph daemon ["kotelid (daemon, single process)"]
        TCP["TCP listener :42137<br/>length-prefixed JSON frames"]
        WEB["Loopback HTTP :42138<br/>SPA dashboard · REST API · SSE"]
        BUS(("in-process<br/>event bus"))
        AGENTS["Agents<br/>(Tokio actors)"]
        STORE[("content-addressed<br/>store · blake3")]
    end

    LLM["LLM providers<br/>mock (offline) · OpenAI-compatible · Anthropic · Gemini · …"]

    CLI & TUI & GUI --> TCP
    HTTP --> WEB
    TCP & WEB <--> BUS
    BUS <--> AGENTS
    AGENTS --> STORE
    AGENTS -.optional.-> LLM
```

| Layer | What lives there |
|---|---|
| **Core runtime** | Rust, Tokio, Serde |
| **Agent model** | Actors built on Tokio channels |
| **Package boundaries** | Provider-neutral ports in `koteli-core`, daemon framing in `koteli-protocol`, concrete adapters in `koteli-infrastructure`, cross-layer composition in `koteli-application` |
| **LLM integration** | OpenAI-compatible, Anthropic/Claude, Google Gemini, OpenCode Zen, and other presets (pluggable and optional; the `mock` selector uses the deterministic `OfflineBackend`) |
| **Storage** | Content-addressed blob store (blake3) or in-memory |

<a id="self-contained"></a>

## 📦 Self-Contained

koteli runs **offline with no external service** on the mock provider. The real
project is the default repository, and volatile in-memory mode is opt-in. Remote
providers need their endpoint and credentials. Shell-enabled profiles default to
transactional host materialization: known project commands run directly, and
unknown or escaping commands require confirmation. Docker/Podman is an optional
hardened mode.

| Requirement | Status |
|-------------|--------|
| Environment variables | None: `cargo build --workspace --exclude koteli-gui` works as-is |
| Native libraries | None linked: the entire workspace is pure Rust |
| External databases | None: runtime state is in-memory or on-filesystem (`.koteli/store/`) |
| External message queues | None: the event bus uses in-process Tokio broadcast channels |
| External LLM APIs | Optional in mock mode; real providers are pluggable |
| Runtime `cargo` dependency | Required for enabled hard Cargo validation checks on a filesystem repository |
| Config file | Optional for offline defaults; `.koteli/koteli.toml` and `.koteli/agents.toml` for provider/profile settings |
| Platform support | Core/CLI/TUI are cross-platform; the GUI runs on Windows and on Linux (Wayland or X11); on Linux, `nix develop` (or direnv) provides its system libraries |

`cargo test` needs no credentials, external service, or running daemon: tests
own their temporary stores, homes, and loopback fixtures
([test isolation](docs/operations/self-contained.md#test-isolation)). The
ignored ConPTY acceptance suite starts its own isolated daemon
([testing strategy](docs/quality/testing-strategy.md#continuous-integration)).

## 🤖 For AI Agents

- [AGENTS.md](AGENTS.md): project summary, hard rules, main commands, and the routing into [`.agents/`](.agents/README.md), which holds the rules, skills (plan, verify with the full gate, debug, refactor, review, docs), and reference facts. Follow it.
- [Document Manifest](docs/document-manifest.md): the required format when creating or modifying docs.
- [Documentation Index](docs/INDEX.md): a machine-parseable manifest of every doc.
- [Glossary](docs/glossary.md): terminology. Entries marked Design/Future are not capability claims.

## 📚 Documentation

> [!NOTE]
> [`docs/`](docs/INDEX.md) is the architecture source of truth, but many pages describe Future work. Trust each page's `Status` line over its prose.

<details>
<summary><b>Core concepts</b></summary>

| Document | Description |
|----------|-------------|
| [Vision](docs/vision/vision.md) | Core philosophy and design principles |
| [Architecture](docs/architecture/architecture.md) | System structure and layer boundaries |
| [Agent Model](docs/agents/agent-model.md) | Agent lifecycle, capabilities, communication (general design; code worker is Current) |
| [Worker Agent](docs/agents/worker-agent.md) | Implemented file-scoped worker/coordinator behavior |
| [Conversational Agent](docs/agents/conversational-agent.md) | CLI/TUI chat loop, tools, authorization boundaries |
| [Event System](docs/core/event-system.md) | Event types, bus, bounded journal, subscriptions |
| [Task System](docs/core/task-system.md) | Task model, state machine, dependency graph |
| [Scheduler](docs/core/scheduler.md) | Task graph processing, resource allocation |
| [Workflow](docs/core/workflow.md) | End-to-end execution flow |
| [Consistency Model](docs/core/consistency-model.md) | File-level consistency and transactions (semantic locking is Future) |
| [Repository Model](docs/core/repository-model.md) | Source control abstraction |
| [Security Model](docs/core/security-model.md) | Capability security, isolation limits, prompt injection stance |
| [Memory Model](docs/agents/memory-model.md) | Multi-layer memory hierarchy (Future design) |
| [MCP Architecture](docs/mcp/architecture.md) | Future protocol layer for MCP tools, resources, sampling, and distributed nodes |

</details>

<details>
<summary><b>Interfaces, configuration, and operations</b></summary>

| Document | Description |
|----------|-------------|
| [Interaction Model](docs/agents/interaction-model.md) | CLI, TUI, GUI, web dashboard, TCP/HTTP API |
| [Configuration](docs/architecture/configuration.md) | Config file, env vars, CLI flags, validation |
| [Node Graph](docs/operations/node-graph.md) | Live agent orchestration visualization (TUI Current; web/GUI Future) |
| [Smart Compaction](docs/architecture/smart-compaction.md) | Chat `/compact` behavior and session persistence |
| [Model Router](docs/operations/model-router.md) | Planned cost-aware model selection and escalation |
| [Observability](docs/operations/observability.md) | Current telemetry plus Future observability design |
| [Semantic Indexing](docs/operations/semantic-indexing.md) | Code understanding design (experimental contracts, no analysis yet) |
| [Knowledge Compression](docs/operations/knowledge-compression.md) | Context reduction design for AI invocations |
| [Project Manager](docs/operations/project-manager.md) | Agent workflow conventions: decomposition, handoff, escalation |
| [Self-Contained](docs/operations/self-contained.md) | Zero-external-dependency design, build/runtime/platform isolation |

</details>

<details>
<summary><b>Quality, structure, and releases</b></summary>

| Document | Description |
|----------|-------------|
| [Error Handling](docs/quality/error-handling.md) | Error type hierarchy, propagation, recovery strategies |
| [Failure Mode](docs/quality/failure-mode.md) | Failure catalog, detection, recovery |
| [Testing Strategy](docs/quality/testing-strategy.md) | Mock-first, multi-level testing |
| [Coding Restrictions](docs/quality/coding-restriction.md) | Agent scope, budgets, gates, forbidden patterns |
| [Project Structure](docs/architecture/project-structure.md) | Crate layout and dependency rules |
| [Generated Dependency Graph](docs/generated/crate-dependencies.md) | Current direct workspace dependencies from `cargo metadata` |
| [Phase 0/12 Release Evidence](docs/quality/phase-12-performance-baseline.md) | Baseline/current benchmarks, binaries, memory, coverage, and reproduction |
| [0.1.0 Compatibility Migration](docs/migrations/phase-12-compatibility-release.md) | Consolidated Rust API, runtime, validation, protocol, endpoint, config, and session migration |
| [Roadmap](docs/vision/roadmap.md) | Implementation phases and milestones |
| [Future Directions](docs/vision/future-directions.md) | Self-improving scheduler, negotiation protocol, CRDT, recursive agents |
| [Glossary](docs/glossary.md) | Complete terminology reference |
| [Document Manifest](docs/document-manifest.md) | How to write docs for LLM consumption (format, template, one-file rule) |

</details>

<details>
<summary><b>Architecture Decision Records (ADR)</b></summary>

| Document | Description |
|----------|-------------|
| [ADR-0001](docs/adr/0001-event-driven-runtime.md) | Event-driven architecture |
| [ADR-0002](docs/adr/0002-actor-model.md) | Actor model for agents |
| [ADR-0003](docs/adr/0003-semantic-locking.md) | Semantic locking over file-level locking (deferred) |
| [ADR-0004](docs/adr/0004-conversational-agent.md) | Conversational agent with tool use |
| [ADR-0005](docs/adr/0005-daemon-owned-agent-loop.md) | Daemon-owned agent loop and tool execution |

</details>

## 🤝 Contributing

Contributions are welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md), and please follow the
[Code of Conduct](CODE_OF_CONDUCT.md). For help, see [SUPPORT.md](SUPPORT.md); report vulnerabilities
privately as described in [SECURITY.md](SECURITY.md). Release notes live in [CHANGELOG.md](CHANGELOG.md).

## 📄 License

koteli is released under the [MIT License](LICENSE).

<div align="center">
<sub>Built with 🦀 Rust and Tokio</sub>
</div>
