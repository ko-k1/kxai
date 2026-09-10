# AGENTS.md — kxai

AI orchestration cluster. Single-process Rust runtime (`kxaid` daemon + `kxai` CLI + `kxai-tui` + `kxai-gui`) with actor agents, event bus, offline `mock` provider default. Pure Rust, no env vars, no external DB/queue required.

- Edition: Rust 2024, stable toolchain (`rust-toolchain.toml`).
- Self-contained: `cargo build --workspace --exclude kxai-gui` works as-is. Tests use `tempfile`/in-memory only — no daemon, DB, or network.
- State lives under `.kxai/` (`kxai.toml`, `daemon.json`, `store/`, `session/`). Never commit `.kxai/`.

## Workspace map

```text
crates/shared/         cross-process value types, IDs, errors, events
crates/core/           deterministic domain + ports (no provider/fs/client/protocol dep)
crates/protocol/       RPC method IDs, frame codec, wire DTOs
crates/client/         typed DaemonClient + endpoint discovery
crates/infrastructure/ concrete adapters (model/repo/tools/process/validation/workflow)
crates/agents/         worker + coordinator behavior only (no provider/env/fs wiring)
crates/application/    cross-layer composition (profiles, backends, daemon services)
crates/semantic/       QUARANTINED experimental — no production package may depend on it
apps/cli/ (kxai)       terminal adapter, gateway + commands, text/JSON output, stable exits 0-5
apps/kxaid/            TCP (:42137) + loopback HTTP daemon, thin controllers only
apps/tui/              ratatui client: model/update/view/session/daemon/shell split
apps/gui/              GPUI client (Windows-focused), pure reducer/model + gateway
scripts/               check_dependency_boundaries.py, generate_dependency_graph.py, check_markdown_links.py
docs/                  source of truth for architecture; docs/generated/ is generated
```

Enforced dependency direction: `shared <- core/protocol <- client/infrastructure/agents <- application <- apps`. Details in `docs/architecture/project-structure.md`. CI + finalize enforce this via `cargo metadata` and symbol-level source checks.

## Build / run

```powershell
# Full local check (all packages, all sources)
cargo check --workspace --all-targets

# Build everything except Windows-focused GUI
cargo build --workspace --exclude kxai-gui

# Run daemon + clients
cargo run -p kxaid -- --http-port 8080
cargo run -p kxai-cli
cargo run -p kxai-cli -- chat
cargo run -p kxai-cli -- task create "test task" --targets src/main.rs
cargo run -p kxai-tui
```

Low-memory: `CARGO_BUILD_JOBS=1 RUSTFLAGS='-C debuginfo=0' cargo test --workspace`.

## Test policy (mock-first, deterministic)

- Default provider is offline `mock` (`OfflineBackend`). Never require real LLM keys in tests.
- Test-only fakes go under `#[cfg(test)]` or `test_support`; never selectable by production composition.
- Use `tempfile::TempDir`/in-memory stores. No hardcoded ports/paths, no external services.
- Every behavior change needs a direct success/failure assertion. State transitions, project paths, protocol compat, and persisted-schema migrations use exhaustive/table-driven coverage.
- No deterministic assertions on LLM output quality, generation patterns, or external latency.
- TUI: reducer tests dispatch `Action -> state + Effect` without a terminal/daemon; view tests use ratatui test buffers. Bounded chat tests must produce + receive concurrently (never fill a full turn before receiving).
- CLI exit contract: `0` success, `1` internal, `2` invalid input, `3` unavailable, `4` unsupported, `5` operation/task failure. Errors go to stderr; stdout stays parseable (text/JSON/NDJSON).

Useful scoped runs:

```powershell
cargo test -p kxai-core
cargo test -p kxai-tui
cargo build -p kxaid
cargo test -p kxai-tui --test terminal_acceptance -- --ignored --nocapture --test-threads=1
```

The `terminal_acceptance` suite is Windows-only ConPTY, ignored by default, one isolated real-daemon scenario per run.

## Style / boundaries (will fail finalize if violated)

- `cargo fmt` is required; match surrounding style, no drive-by reformats.
- No panics in LLM adapter / repository / scheduler paths — return typed errors.
- `kxai-core` has no provider, filesystem, client, protocol, daemon, or executable dependency.
- Transport consumers import DTOs from `kxai-protocol`, never `kxai_shared::protocol` (one-release compat bridge only).
- Framing is owned by `kxai-protocol`. No client `transport.rs` wrappers; server never depends on client mechanics.
- `kxai-agents` never does provider env/key lookup, never touches `kxai-infrastructure`, never uses removed `WorkerAgent`/`AppBehaviorFactory`/`set_runtime` symbols.
- CLI is an adapter: no `Runtime`/`EventBus`/`Scheduler::new`, no direct provider/filesystem/validation assembly below the binary root; no `process::exit` in `commands/`. Raw RPC method strings are forbidden — use `kxai_protocol::RpcMethod`.
- TUI `model`/`update`/`view` do no production filesystem I/O, import no infrastructure, and own no frame caches/geometry/hover state (those live in `RenderState`). Views render immutable snapshots, never `SessionStore`/`ShellSession` directly. Chat/event channels are bounded only.
- GUI `model.rs` stays GPUI/client/tokio/fs/env-free; `app.rs` routes through the gateway, never imports `kxai_client`/`DaemonClient` directly.
- Production code never depends on `kxai-semantic` and never declares `Mock*` types (fakes live in test code).
- After manifest changes, regenerate `docs/generated/crate-dependencies.md` via `python scripts/generate_dependency_graph.py` (never edit by hand).
- Markdown: keep repository-local links valid; docs use `Status: **Current ...**` headers — mark aspirational work as Future, never as shipped. When creating or modifying docs, follow the document manifest ([docs/document-manifest.md](docs/document-manifest.md)).

## Coding restrictions (see `docs/quality/coding-restriction.md`; enforceable subset in `docs/core/security-model.md`)

- Scope: AI must never modify anything outside its assigned scope. Every file write/delete/rename/execution is validated against the agent capability boundary. Task scope = `task.context_refs`; out-of-scope path → deny + log.
- Limits: max 500 lines per single file write, max 10 files per task, max 2000 lines file-read context. Budgets: 4000 tokens / 120s wall-clock / 3 retries — agents cannot raise their own budget, spawn agents, escalate roles, or modify capabilities/validation/event log.
- Quality: no secrets in code/comments/docs/logs; no `unsafe` without human approval; no breaking public trait/fn/type signature without coordinator consensus; no file deletion without review; no blind dependency upgrades (must keep tests green).
- Validation gates (all 6 must pass, no bypass): 1 AST, 2 type check, 3 lint, 4 security policy, 5 existing tests, 6 semantic/interface check. Hard gates (1,2,4,6) reject immediately; 3 validation failures → escalate to human.
- Forbidden: `eval`/dynamic exec, shell strings (use structured `run_command { program, args, workdir, timeout }` + `CommandPolicy`), direct FS access outside snapshot, secret env reads, `/proc`/`/sys`, socket creation, shared mutable inter-agent state, capability/event-bus mutation, validation skipping, error/capability-log suppression, secrets in logs, external exfiltration beyond the configured LLM API.
- Comments: every non-trivial process or behavior thing must include a comment explaining the process/behavior and why — state transitions, scheduler/event/protocol decisions, validation/commit binding, capability checks, migration/compat handling, bounds and saturation paths. Document `// WHY:`, `// SAFETY:`, `// INVARIANT:` where applicable; `///` on all public items. Never restate the code; explain the intent and the contract the next reader must preserve.

## Finalize (required before done)

Run this full gate on Windows before declaring work complete. It covers fmt check, check + clippy strict + test across all packages and all sources, plus boundary/docs enforcement. Do not skip the GUI package locally; Linux CI is the only place that excludes it.

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
python scripts/check_dependency_boundaries.py
python scripts/generate_dependency_graph.py --check
python scripts/check_markdown_links.py
```

Notes:

- `--workspace` = test/check all packages; `--all-targets` = all sources (lib + bins + tests + benches + examples). That combination is the required "all packages and sources" coverage.
- Strict Clippy means zero warnings: `-- -D warnings`. Fix the lint, do not add `#[allow]` unless the existing codebase already does so for that case.
- `fmt check` is read-only verification (`-- --check`). To fix, run `cargo fmt --all`.
- Linux CI variant excludes the Windows-focused GUI: append `--exclude kxai-gui` to the `check`/`clippy`/`test` lines and run the same three Python scripts (see `.github/workflows/rust.yml`). A separate `cargo check -p kxai-gui` / `cargo clippy -p kxai-gui -- -D warnings` still applies where the GUI toolchain is available.
- If `docs/generated/crate-dependencies.md` is reported stale, regenerate it and re-run `--check`.
- Finalize test failures are release blockers: reproduce with a regression test first, then fix, then re-run the whole gate (not just the one package you touched).
