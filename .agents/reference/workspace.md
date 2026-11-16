# Workspace

## Packages

| Directory | Package (`-p`) | Owns |
|---|---|---|
| `crates/shared/` | `koteli-shared` | cross-process value types, IDs, errors, events |
| `crates/core/` | `koteli-core` | deterministic domain and ports |
| `crates/protocol/` | `koteli-protocol` | RPC method IDs, frame codec, wire DTOs |
| `crates/client/` | `koteli-client` | typed `DaemonClient` and endpoint discovery |
| `crates/graph/` | `koteli-graph` | pure agent graph model: kept by the daemon, drawn by the TUI and GUI |
| `crates/infrastructure/` | `koteli-infrastructure` | concrete adapters: model, repository, tools, process, validation, workflow |
| `crates/agents/` | `koteli-agents` | worker and coordinator behavior |
| `crates/application/` | `koteli-application` | cross-layer composition: profiles, backends, daemon services |
| `crates/semantic/` | `koteli-semantic` | pure syntactic code graph (tree-sitter) |
| `apps/kotelid/` | `kotelid` | TCP and loopback HTTP daemon |
| `apps/cli/` | `koteli-cli` | terminal adapter: gateway, commands, text/JSON output |
| `apps/tui/` | `koteli` | ratatui client: model, update, view, session, daemon, shell |
| `apps/gui/` | `koteli-gui` | GPUI client (Windows; Linux via Wayland/X11) |

Layering between them: [architecture rules](../rules/architecture.md); details: [project structure](../../docs/architecture/project-structure.md).

## Top-level paths

| Path | Holds |
|---|---|
| `docs/` | architecture source of truth — start at [`docs/INDEX.md`](../../docs/INDEX.md), whose page tables are generated; `docs/generated/` is script output |
| `dev/` | trackers: `now.md` (the active Initiative), `tasks.md`, and [`gaps.md`](../../dev/gaps.md) (what exists per component) |
| `scripts/` | CI checks (dependency boundaries, generated graph, Markdown links, docs pages and index, agent files) and manual helpers |
| `.agents/` | agent rules, skills, references, and plans ([map](../README.md)) |
| `.github/workflows/` | `rust.yml` (Linux CI gate) and `macos-binaries.yml` (release binaries) |
| `rust-toolchain.toml` | the pinned Rust 1.100.0 toolchain with rustfmt and Clippy |
| `.koteli/` | local project state, never committed — layout in [local state](../../docs/operations/self-contained.md#local-state) |
