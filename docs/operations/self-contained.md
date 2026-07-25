---
title: Self-Contained
tags: [isolation, dependencies, build, cross-platform]
related: [../architecture/architecture.md, ../core/repository-model.md, ../core/security-model.md, ../architecture/configuration.md]
glossary: [Configuration, Capability, Sandbox]
priority: required
reading_order: 2
---

# Self-Contained

kxai is designed as a **zero-external-dependency** application. It does not require any other services, databases, native libraries, or environment variables to build, test, and run.

## Build Isolation

| Requirement | Status |
|-------------|--------|
| Environment variables | None required — `cargo build --workspace --exclude kxai-gui` works with zero env vars |
| Native library linking | None — the entire workspace compiles to pure Rust. No `links =` keys, no `#[link(...)]`, no `cc`/`cmake`/`pkg-config` |
| C compiler toolchain | Not needed — no `cc` crate, no C FFI |
| OpenSSL | Not linked — TLS uses `rustls` (pure Rust) |
| External LLM APIs | Optional — the compatible `mock` provider name selects deterministic `OfflineBackend` |

The GUI (`kxai-gui`) is the only crate with native platform dependencies (Metal on macOS, X11/Wayland on Linux, Win32 on Windows via gpui). It is excluded from the default build with `--exclude kxai-gui`.

## Runtime Isolation

| Dependency | Status |
|------------|--------|
 | External databases | None — runtime state is in-memory (`HashMap`-backed stores) or optionally on-filesystem (`FilesystemRepository` with content-addressed blob store at `{repo}/.kxai/store/`) |
| External message queues | None — event bus uses in-process `tokio::sync::broadcast` channels |
| External processes | Optional — materialized validation and authorized tools can launch host Cargo, Git, or rustc; the baseline validation adapter does not |
| `cargo` on PATH | Required only for configured Cargo validation. An unavailable required typecheck fails; unavailable optional lint/test checks are `Skipped` |
| LLM providers | Optional — `OfflineBackend` completes without a network call. Real providers (OpenAI, Anthropic, Gemini, etc.) are pluggable via `--llm-provider` |

### Config

- **File**: `.kxai/kxai.toml` at project root (optional). If absent, all settings use defaults.
- **Environment variables**: None required at build or runtime. API keys for LLM providers can be set via `KXAI_LLM_API_KEY` or provider-specific vars, but are never checked when the `mock` selector uses `OfflineBackend`.
- **CLI flags**: All configurable via command-line flags. No config file needed.

### State

- **Port file**: `.kxai/daemon.json` — written by daemon at startup, cleaned up on shutdown. Discovered by walking up from CWD.
- **Blob store**: `.kxai/store/` — content-addressed blobs (blake3), trees (canonical JSON), and snapshot commit log. Only written when using `FilesystemRepository`.
- **User endpoint state**: In addition to the project endpoint, the daemon may
  write one endpoint file in the platform user-data directory so clients
  outside a project can discover it. Project repository/configuration data
  remains project-local.

The user endpoint path is:

- Windows: `%LOCALAPPDATA%\kxai\daemon.json`, falling back to `%APPDATA%`;
- Unix: `$XDG_RUNTIME_DIR/kxai/daemon.json`, then
  `$XDG_STATE_HOME/kxai/daemon.json`, then
  `$HOME/.local/state/kxai/daemon.json`.

Shutdown removes project and user endpoint files only when their recorded PID
and port still match the stopping daemon. If another daemon replaced an
endpoint, the newer file is preserved.

## Platform Isolation

| Platform | Status |
|----------|--------|
| Windows | Full support — all crates compile and run. GUI excluded (require gpui). |
| macOS | Full support — same as Windows. GUI also works (Metal via gpui). |
| Linux | Full support — GUI works (X11/Wayland via gpui). |

The same contracts compile across supported platforms. Narrow
`#[cfg(windows)]`/`#[cfg(unix)]` branches implement native link/reparse-point
checks and platform-specific tests.

## Test Isolation

All tests run without external services:

- Sandbox tests: `tempfile::TempDir` for filesystem isolation
- Capability tests: `InMemoryRepository`
- Repository tests: `tempfile::TempDir` + content store backed by temp files
- Validation tests: pure checks plus isolated temporary Rust workspaces for
  materialized Cargo validation

```bash
# Run all tests (no env vars, no daemon, no database)
cargo test --workspace
```

---

## Related

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | System architecture and layer boundaries |
| [Repository Model](../core/repository-model.md) | FilesystemRepository and sandbox stores |
| [Security Model](../core/security-model.md) | Capability enforcement and sandbox isolation |
| [Configuration](../architecture/configuration.md) | kxai.toml config file format and CLI flags |
