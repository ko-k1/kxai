<div align="center">

<img src=".github/assets/banner.svg" alt="koteli — AI is cognition, not infrastructure" width="100%">

[![CI](https://img.shields.io/github/actions/workflow/status/ko-k1/kxai/rust.yml?branch=dev&style=for-the-badge&labelColor=000000&color=9c73d9&label=CI)](https://github.com/ko-k1/kxai/actions/workflows/rust.yml)
[![License](https://img.shields.io/badge/license-MIT-9c73d9?style=for-the-badge&labelColor=000000)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-2024_edition-9c73d9?style=for-the-badge&labelColor=000000&logo=rust&logoColor=white)](rust-toolchain.toml)
[![Version](https://img.shields.io/badge/version-0.2.0--rc.1-9c73d9?style=for-the-badge&labelColor=000000)](CHANGELOG.md)
[![Platform](https://img.shields.io/badge/platform-linux_|_macOS_|_windows-9c73d9?style=for-the-badge&labelColor=000000)](docs/operations/self-contained.md)
[![LLM](https://img.shields.io/badge/LLM-any_provider_or_offline_mock-9c73d9?style=for-the-badge&labelColor=000000)](#self-contained)
[![Stars](https://img.shields.io/github/stars/ko-k1/kxai?style=for-the-badge&labelColor=000000&color=9c73d9)](https://github.com/ko-k1/kxai/stargazers)

[Quick Start](#quick-start) · [Architecture](#architecture) · [Docs](docs/INDEX.md) · [Roadmap](docs/vision/roadmap.md) · [Contributing](CONTRIBUTING.md)

<img src=".github/assets/demo.gif" alt="The koteli TUI on the offline mock provider: a chat turn, then the live agent node graph" width="90%">

</div>

koteli is a single-process Rust AI orchestration runtime. You **talk to AI in chat**,
and it reads, edits, and runs commands in your project, asking before each write and
command. Ask for agents, and it hands them parts of the work. Delegated coding tasks,
planned, checked, and reviewed by the runtime and drawn live as a node graph, are there
when you [turn them on](docs/architecture/configuration.md#kotelitoml).

> [!IMPORTANT]
> **Deterministic parts belong to the system; non-deterministic parts go to AI.**
> The runtime owns automation, scheduling, state, and event routing. AI owns reasoning,
> planning, research, code generation, analysis, and creative work: any knowledge
> task, not just software development.

## Quick Start

The [releases](https://github.com/ko-k1/kxai/releases) have programs for macOS and x86-64
Linux, and the first commands to run with them. To build from source:

```bash
# Build everything except the GUI (on Linux it needs windowing libraries:
# docs/operations/self-contained.md#gui-on-linux)
cargo build --workspace --exclude koteli-gui

# Run the daemon in your project (TCP :42137, loopback HTTP dashboard :42138, or free ports
# when those are taken; --port / --http-port choose them). Each project has its own.
cargo run -p kotelid

# Chat: the default entry point. Set up a model first: `koteli-cli login <provider>`,
# then /models or `koteli-cli ask --model <provider>/<model>`; without one a turn says
# how. `kotelid --llm-provider mock` runs fully offline instead.
cargo run -p koteli-cli

# Terminal dashboard: task list, chat, and node graph
cargo run -p koteli
```

<details>
<summary>More commands, local state, and exit statuses</summary>

```bash
cargo run -p koteli-cli -- chat                    # explicit chat subcommand
cargo run -p koteli-cli -- ask --yes "add input validation to src/parse.rs"  # one scripted turn (--yes allows its writes and commands; with no model set up it exits 3 and says how to set one up)
cargo run -p koteli-cli -- task list               # delegated tasks, with `[subagents] run_coding_task = true` in ~/.koteli/koteli.toml
cargo run -p koteli-cli -- --output json status    # machine-readable (trace and log use NDJSON; chat/start are text-only)
```

Configuration works as in other agent harnesses. `~/.koteli/` is the user level and
is always loaded: `koteli.toml`, `agents.toml`, prompts, and the TUI's settings and
sessions. A repository gets a `.koteli/` configuration of its own only when you run
`/init` in the TUI, and it then states that project's differences. State is kept out
of the repository: the store, the web cache, and the daemon's per-project runtime files
live under `~/.koteli/runtime/`, and a commit stages its files in
`.koteli/store/transactions/` only while it runs. See
[Configuration](docs/architecture/configuration.md#configuration-levels) and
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
| Security | Agent paths pass a Git-compatible `.agentignore` boundary; writes and commands happen in the project after a confirmation, and `/undo` takes a turn back; OCI isolation of commands is optional |

## Self-Contained

koteli runs offline with no external service on the mock provider when it is named
(`kotelid --llm-provider mock`); a real model needs a login and a pick. The real project
is the default repository; volatile in-memory mode is explicit. Remote providers need
their endpoint and credentials. Commands run on the host, in the project; Docker/Podman
is an optional hardened mode.

| Requirement | Status |
|-------------|--------|
| Environment variables | None: `cargo build --workspace --exclude koteli-gui` works as-is |
| Native libraries | None to install: no system library is linked. Cargo builds the tree-sitter parser's bundled C, so a C compiler is needed |
| External databases / queues | None: state is in memory or in local files under `~/.koteli/runtime/`; the event bus is in-process Tokio broadcast channels |
| External LLM APIs | Optional with the offline `mock` (named with `--llm-provider mock`); real providers are pluggable |
| Runtime `cargo` | Required for enabled hard Cargo validation checks on a filesystem repository |
| Config file | Optional offline; `~/.koteli/koteli.toml` and `~/.koteli/agents.toml` for provider/profile settings |
| Platforms | Core/CLI/TUI are cross-platform; the GUI runs on Windows and Linux (Wayland or X11), where `nix develop` (or direnv) provides its system libraries |

`cargo test` needs no credentials, external service, or running daemon
([test isolation](docs/operations/self-contained.md#test-isolation)); the ignored
ConPTY acceptance suite starts its own isolated daemon
([testing strategy](docs/quality/testing-strategy.md#continuous-integration)).

## Documentation

[`docs/`](docs/INDEX.md) is the architecture source of truth. Many pages are
designs that are only partly built, so each page's `Status` line carries one
of four labels (`Current`, `Partial`, `Experimental`, `Future`), and the
[documentation index](docs/INDEX.md) lists every page with its label.
[`dev/gaps.md`](dev/gaps.md) says what exists per component. AI agents start at
[AGENTS.md](AGENTS.md), which routes into [`.agents/`](.agents/README.md); docs follow
the [Document Manifest](docs/document-manifest.md), and the [Glossary](docs/glossary.md)
defines terms (an entry does not say whether a thing is built; the page it links does).

Good first pages: [Vision](docs/vision/vision.md),
[Architecture](docs/architecture/architecture.md),
[Interaction Model](docs/agents/interaction-model.md),
[Configuration](docs/architecture/configuration.md),
[Security Model](docs/core/security-model.md), and the
[Roadmap](docs/vision/roadmap.md).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).
Help: [SUPPORT.md](SUPPORT.md). Vulnerabilities: [SECURITY.md](SECURITY.md).
Changes: [CHANGELOG.md](CHANGELOG.md). Licensed under [MIT](LICENSE).
