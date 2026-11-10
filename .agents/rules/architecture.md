---
description: Crate layering and package boundaries for workspace code and manifests.
paths:
  - "crates/**"
  - "apps/**"
  - "**/Cargo.toml"
---

# Architecture rules

Direction: `shared <- core/protocol <- client/infrastructure/agents <- application <- apps`; only `application` uses `semantic`. Reason: agents stay testable without I/O; executables stay the only composition roots.

CI enforces the table below with `scripts/check_dependency_boundaries.py`. Run it right after you change an import, a dependency, or a `Cargo.toml` — its message names the broken boundary. After any `Cargo.toml` change, also regenerate `docs/generated/crate-dependencies.md` with `python scripts/generate_dependency_graph.py`.

| Package | Must not |
|---|---|
| `koteli-core` | depend on provider, filesystem, client, protocol, daemon, or executable code |
| `koteli-shared` | own transport or wire types — `koteli-protocol` does |
| `koteli-agents` | look up provider env/keys or use `koteli-infrastructure` |
| `kotelid` | depend on `koteli-client`, `koteli-core`, or `koteli-infrastructure` |
| `koteli-cli` | assemble `Runtime`/`EventBus`/`Scheduler`, call `process::exit` in `commands/`, or spell RPC methods as strings (use `RpcMethod`) |
| `koteli` (TUI) | do filesystem I/O, import infrastructure, or hold frame state outside `RenderState` in `model`/`update`/`view`; read `SessionStore`/`ShellSession` in views; use unbounded chat/event channels (they freeze the terminal under load) |
| `koteli-gui` | use GPUI, client, tokio, fs, or env in `model.rs`, or `koteli_client` in `app.rs` |
| `koteli-semantic` | depend on workspace crates or do I/O |
| `koteli-graph` | depend on anything but `koteli-shared` and `koteli-protocol`, or use I/O, env, an async runtime, or a UI toolkit (`gpui`, `ratatui`, `crossterm`) |

Not checked by CI:

- `kotelid` controllers stay thin: use cases come from `koteli-application`, framing from `koteli-protocol`.
- CLI exit contract: `0` success, `1` internal, `2` invalid input, `3` unavailable, `4` unsupported, `5` operation/task failure. Errors go to stderr; stdout stays parseable (text/JSON/NDJSON).
- The build stays self-contained: `cargo build --workspace --exclude koteli-gui` needs no setup. Add no required env var, native library, or setup step.

Package map: [workspace](../reference/workspace.md); details: [project structure](../../docs/architecture/project-structure.md).
