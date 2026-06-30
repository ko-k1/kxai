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
| External LLM APIs | Optional — `MockBackend` is the default LLM backend used when no provider is specified |

The GUI (`kxai-gui`) is the only crate with native platform dependencies (Metal on macOS, X11/Wayland on Linux, Win32 on Windows via gpui). It is excluded from the default build with `--exclude kxai-gui`.

## Runtime Isolation

| Dependency | Status |
|------------|--------|
 | External databases | None — runtime state is in-memory (`HashMap`-backed stores) or optionally on-filesystem (`FilesystemRepository` with content-addressed blob store at `{repo}/.kxai/store/`) |
| External message queues | None — event bus uses in-process `tokio::sync::broadcast` channels |
| External processes | None — the daemon (`kxaid`) is built from this workspace, not installed externally |
| `cargo` on PATH | Optional — `CommandValidationPipeline` probes for `cargo` at construction. When absent, `TypeCheck`, `Lint`, and `Tests` checks are skipped with a passing result |
| LLM providers | Optional — `MockBackend` completes instantly with no network calls. Real providers (OpenAI, Anthropic, Gemini, etc.) are pluggable via `--llm-provider` |

### Config

- **File**: `.kxai/kxai.toml` at project root (optional). If absent, all settings use defaults.
- **Environment variables**: None required at build or runtime. API keys for LLM providers can be set via `KXAI_LLM_API_KEY` or provider-specific vars, but are never checked if using `MockBackend`.
- **CLI flags**: All configurable via command-line flags. No config file needed.

### State

- **Port file**: `.kxai/daemon.json` — written by daemon at startup, cleaned up on shutdown. Discovered by walking up from CWD.
- **Blob store**: `.kxai/store/` — content-addressed blobs (blake3), trees (canonical JSON), and snapshot commit log. Only written when using `FilesystemRepository`.
- **No system-level state**: No `~/.kxai/`, no registry keys, no config in system directories. Everything is project-local.

## Platform Isolation

| Platform | Status |
|----------|--------|
| Windows | Full support — all crates compile and run. GUI excluded (require gpui). |
| macOS | Full support — same as Windows. GUI also works (Metal via gpui). |
| Linux | Full support — GUI works (X11/Wayland via gpui). |

The codebase has **zero `#[cfg]` platform guards** — no `#[cfg(windows)]`, `#[cfg(unix)]`, `#[cfg(target_os)]` anywhere. The same code compiles across all platforms.

## Test Isolation

All tests run without external services:

- Sandbox tests: `tempfile::TempDir` for filesystem isolation
- Capability tests: in-memory `MockRepository`
- Repository tests: `tempfile::TempDir` + content store backed by temp files
- Validation tests: pure logic, no subprocesses

```bash
# Run all tests (no env vars, no daemon, no database)
cargo test --workspace --exclude kxai-gui
```

---

## Related

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | System architecture and layer boundaries |
| [Repository Model](../core/repository-model.md) | FilesystemRepository and sandbox stores |
| [Security Model](../core/security-model.md) | Capability enforcement and sandbox isolation |
| [Configuration](../architecture/configuration.md) | kxai.toml config file format and CLI flags |
