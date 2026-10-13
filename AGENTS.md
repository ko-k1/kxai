# AGENTS.md — koteli

Single-process Rust runtime (`kotelid` daemon + `koteli-cli` CLI + `koteli` TUI + `koteli-gui`) with actor agents, event bus, offline `mock` provider default. Pure Rust 2024 (stable toolchain via `rust-toolchain.toml`), no required env vars (optional provider/web keys only), no external DB/queue. State lives under `.koteli/` (`koteli.toml`, `daemon.json`, `store/`, `session/`). Never commit `.koteli/`.

> This file is the canonical agent source of truth. It is loaded every session — keep it short and imperative. Link to `docs/`; do not duplicate it. If you add a tool-specific file (`CLAUDE.md`, `.cursor/rules/`, `GEMINI.md`), keep it thin and import this file (`@AGENTS.md`) instead of forking rules.
> One architectural fact explains the rest: deterministic parts belong to the system, non-deterministic parts go to AI. The runtime owns scheduling, state, and event routing; AI owns reasoning and generation.

## Workspace map

```text
crates/shared/         cross-process value types, IDs, errors, events
crates/core/           deterministic domain + ports (no provider/fs/client/protocol dep)
crates/protocol/       RPC method IDs, frame codec, wire DTOs
crates/client/         typed DaemonClient + endpoint discovery
crates/infrastructure/ concrete adapters (model/repo/tools/process/validation/workflow)
crates/agents/         worker + coordinator behavior only (no provider/env/fs wiring)
crates/application/    cross-layer composition (profiles, backends, daemon services)
crates/semantic/       pure syntactic code graph (tree-sitter); only application depends on it
apps/cli/ (koteli-cli) terminal adapter, gateway + commands, text/JSON output, stable exits 0-5
apps/kotelid/          TCP (:42137) + loopback HTTP daemon, thin controllers only
apps/tui/ (koteli)     ratatui client: model/update/view/session/daemon/shell split
apps/gui/              GPUI client (Windows-focused), pure reducer/model + gateway
scripts/               check_dependency_boundaries.py, generate_dependency_graph.py, check_markdown_links.py
docs/                  source of truth for architecture; docs/generated/ is generated
```

Enforced direction: `shared <- core/protocol <- client/infrastructure/agents <- application <- apps`; `semantic` has no workspace deps and only `application` uses it. Reason: agents stay testable without I/O; executables stay the only composition roots. Details: `docs/architecture/project-structure.md`. CI + finalize enforce via `cargo metadata` and symbol-level checks.

## Commands (copy-paste; PowerShell)

```powershell
# Fast checks — run these first, scoped to what you touched
cargo check -p <crate> --all-targets
cargo test -p <crate>            # e.g. cargo test -p koteli-core, cargo test -p koteli
cargo build -p kotelid

# Full gate — expensive, run once after focused tests pass
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
cargo test --workspace --doc        # --all-targets skips doctests
python scripts/check_dependency_boundaries.py
python scripts/generate_dependency_graph.py --check
python scripts/check_markdown_links.py

# Run daemon + clients
cargo run -p kotelid -- --http-port 8080
cargo run -p koteli-cli
cargo run -p koteli-cli -- chat
cargo run -p koteli-cli -- task create "test task" --targets src/main.rs
cargo run -p koteli-cli -- dashboard   # login link for the daemon's web dashboard
cargo run -p koteli
```

- `cargo build --workspace --exclude koteli-gui` works as-is with no setup. Reason: the build is self-contained by design; do not add setup steps.
- Low-memory: `$env:CARGO_BUILD_JOBS=1; $env:RUSTFLAGS='-C debuginfo=0'; cargo test --workspace` (bash: `CARGO_BUILD_JOBS=1 RUSTFLAGS='-C debuginfo=0' cargo test --workspace`).
- NEVER run as routine: `cargo test -p koteli --test terminal_acceptance` (Windows-only ConPTY, ignored by default, one isolated real-daemon scenario per run). Only run it with `--ignored --nocapture --test-threads=1` when you touched terminal/daemon wiring.
- Linux CI excludes the GUI: append `--exclude koteli-gui` to `check`/`clippy`/`test`. Locally, do not skip the GUI.

## How to work

- State the outcome, not the steps; then explore before editing. Read the target crate + its `docs/` page first — do not paste whole docs into context.
- Scope big tasks first: for anything touching >2 files, plan (files, behavior changes, tests) and get agreement before writing code.
- Stay in scope: only touch task-assigned files + explicit read-only deps. Out-of-scope path → stop and ask.
- Validate plan before editing: confirm files exist, are in scope, and approach is feasible; if not, discard plan and recreate. Reason: invalid plans cause out-of-scope edits and wasted retries.
- Check dirty tree before editing: run `git status`/`git diff` and review uncommitted work; fix small issues and commit minimal working state; if largely broken, refactor then re-review until clean (restart review from zero if still dirty); start new edits only from clean tree. Reason: editing on a dirty tree hides breakage and mixes concerns.
- One task per session; verify by execution (run the commands, paste the verbatim error). Do not claim "done" from reading code alone.

## Boundaries (highest value per token)

- Allowed: `crates/<touched-crate>/`, its tests, `docs/` pages for behavior you changed.
- Ask first: `docs/migrations/` guides or persisted schemas (add a new migration/guide, never rewrite an applied one); new production dependencies; file deletion/rename.
- NEVER: commit `.koteli/` or secrets; edit `docs/generated/` by hand (regenerate via `python scripts/generate_dependency_graph.py`); rewrite an applied migration guide; declare `Mock*` types in production code (fakes live under `#[cfg(test)]` / `test_support` only).
- NEVER put secrets, credentials, or personal data in code, comments, docs, logs, or this file. Reason: this file ships in context and in git.

## Code review rules

Flag only what CI cannot: boundary violations below, missing success/failure test for a behavior change, unbounded channels, raw RPC strings, direct I/O in pure layers. Do not flag formatting — `cargo fmt` + Clippy own style.

## Code style (only what a competent contributor gets wrong)

- `cargo fmt` required; match surrounding style, no drive-by reformats.
- No panics in LLM adapter / repository / scheduler paths — return typed errors. Reason: those paths run inside the daemon event loop; a panic kills orchestration instead of one task.
- `koteli-core` has no provider, filesystem, client, protocol, daemon, or executable dependency.
- `koteli-protocol` defines the wire DTOs and framing; `koteli-shared` owns no transport types. No client `transport.rs` wrappers; server never depends on client mechanics.
- `koteli-agents` never does provider env/key lookup, never touches `koteli-infrastructure`, never uses removed `WorkerAgent`/`AppBehaviorFactory`/`set_runtime` symbols. Reason: agents are pure behavior; wiring lives in `application` / binary roots.
- CLI is an adapter: no `Runtime`/`EventBus`/`Scheduler::new`, no direct provider/filesystem/validation assembly below the binary root; no `process::exit` in `commands/`. Raw RPC method strings forbidden — use `koteli_protocol::RpcMethod`.
- TUI `model`/`update`/`view` do no production filesystem I/O, import no infrastructure, own no frame caches/geometry/hover state (those live in `RenderState`). Views render immutable snapshots, never `SessionStore`/`ShellSession` directly. Chat/event channels are bounded only. Reason: unbounded channels + direct I/O freeze the terminal under load.
- GUI `model.rs` stays GPUI/client/tokio/fs/env-free; `app.rs` routes through the gateway, never imports `koteli_client`/`DaemonClient` directly.
- Comments explain why, not what: `// WHY:` / `// SAFETY:` / `// INVARIANT:` on state transitions, scheduler/event/protocol decisions, capability checks, migration/compat handling, bounds and saturation paths. `///` on all public items.

## Test policy (mock-first, deterministic)

- Default provider is offline `mock` (`OfflineBackend`). Never require real LLM keys in tests.
- Use `tempfile::TempDir`/in-memory stores. No hardcoded ports/paths, no daemon/DB/network in tests.
- Every behavior change needs a direct success + failure assertion. State transitions, project paths, protocol compat, and persisted-schema migrations need exhaustive/table-driven coverage.
- No deterministic assertions on LLM output quality, generation patterns, or external latency.
- TUI: reducer tests dispatch `Action -> state + Effect` without a terminal/daemon; view tests use ratatui test buffers. Bounded chat tests produce + receive concurrently (never fill a full turn before receiving).
- CLI exit contract: `0` success, `1` internal, `2` invalid input, `3` unavailable, `4` unsupported, `5` operation/task failure. Errors go to stderr; stdout stays parseable (text/JSON/NDJSON).

## Known traps

- Daemon ports: TCP `:42137` and loopback HTTP `:42138` are the defaults; `8080` in examples is an `--http-port` override — check the flag before assuming. Tests must not hardcode any of them.
- `terminal_acceptance` looks like a normal test target but spawns ConPTY + a real daemon; running it in a full-suite loop wastes minutes. Prefer reducer/buffer tests.
- After any `Cargo.toml` change, `docs/generated/crate-dependencies.md` goes stale; regenerate and re-run `--check` (see Definition of Done).
- Markdown: keep repo-local links valid and mark aspirational work `Future`, never shipped. Follow `docs/document-manifest.md` when creating/modifying docs.

## Definition of Done (self-verify before declaring complete)

- [ ] Focused `check` + `test -p <crate>` green for what you touched.
- [ ] Behavior change has success + failure assertions; no LLM-quality/latency assertions.
- [ ] `cargo fmt` clean; Clippy strict (`-D warnings`) clean — fix the lint, no new `#[allow]`.
- [ ] Full finalize gate green on Windows (commands above); if `Cargo.toml` changed, regenerated `crate-dependencies.md`.
- [ ] No scope, secret, or boundary violations; errors on stderr, stdout parseable.
- [ ] Reviewed `git diff`/`status`; verified no scope/secret/boundary/docs violation against `docs/core/security-model.md`, `docs/quality/coding-restriction.md`, `docs/document-manifest.md`. Reason: diff review is the only cheap catch for boundary drift CI misses.

Notes: `--workspace` = all packages; `--all-targets` = lib + bins + tests + benches + examples. `fmt --check` is read-only; fix with `cargo fmt --all`. Finalize failures are release blockers: reproduce with a regression test first, fix, then re-run the whole gate (not just one package).

## Where details live (link, do not duplicate)

- Architecture/boundaries: `docs/architecture/project-structure.md`
- Agent scope + validation gates + forbidden patterns (enforceable subset): `docs/core/security-model.md`; target policy: `docs/quality/coding-restriction.md`
- Testing strategy: `docs/quality/testing-strategy.md`
- Doc standard: `docs/document-manifest.md`
- CI variant: `.github/workflows/rust.yml`

## Maintain this file

Treat it like code: update it in the same PR that changes a command or convention. Add a rule only after an agent repeats the same costly mistake twice (include `Reason:`); prune rules the agent already follows or tooling now enforces. Keep under ~200 lines — move procedures to skills/scripts and subtree rules to nested files.
