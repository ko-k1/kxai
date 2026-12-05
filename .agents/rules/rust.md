---
description: Correctness, comment, and test rules for Rust code that fmt, Clippy, and CI do not enforce.
paths:
  - "**/*.rs"
  - "**/tests/**"
---

# Rust rules

Only what a competent contributor gets wrong — `cargo fmt` and Clippy own style.

## Errors

- No panics in LLM adapter / repository / scheduler paths — return typed errors. Reason: those paths run inside the daemon event loop; a panic kills orchestration instead of one task.
- Never discard a result with `let _ =` on a state transition, durable write, protocol send, or shutdown join, and never let `unwrap_or_default` turn a serialization, config, status, or persistence failure into plausible empty data.
- Reusable crates return typed errors with stable categories; `anyhow` stays at executable boundaries. Retriable vs terminal is explicit data, never parsed from error strings.

## Concurrency

- The runtime is the single writer of runtime state; broadcast lag never drives core state.
- Every spawned task has an owner, a cancellation path, and an observed join.
- Channels are bounded unless a documented bound exists outside the channel; never hold a lock across network, subprocess, or unrelated awaited work.
- Never lock a `std::sync::Mutex` twice in one statement, as a struct literal that calls `lock()` for two fields does: a guard made in an expression lives to the end of the statement, so the second lock deadlocks silently. Copy the data into a `let` first. Reason: an offline benchmark hung for an hour on exactly this.

## I/O and security

- Project-relative paths and process workdirs go through the shared project path policy (validated in `koteli-core`, resolved by `ProjectPathResolver`), never ad-hoc joins. Reason: it is the path security boundary ([security model](../../docs/core/security-model.md)).
- Durable files are replaced via temp file → flush → sync → rename, with recovery.
- Secrets are redacted at log and DTO boundaries and never stored in public DTOs.

## Comments

- Comments explain why, not what: `// WHY:` / `// SAFETY:` / `// INVARIANT:` on state transitions, scheduler/event/protocol decisions, capability checks, migration/compat handling, bounds and saturation paths. `///` on all public items.

## Tests

Suite catalog, CI layers, and what each kind of check proves: [testing strategy](../../docs/quality/testing-strategy.md). TUI and GUI tests have rules of their own: [clients](clients.md#tests).

- Tests are hermetic and own everything they touch: `tempfile::TempDir` or in-memory stores, the `mock` provider (`OfflineBackend`) or a local fixture server, and any listener or process they start, on an OS-assigned port. Never real LLM keys, external services, hardcoded ports or paths, or the user's daemon or `~/.koteli` — give any process you spawn that could reach them its own `HOME` and `USERPROFILE`.
- A CLI test of a command that needs a daemon, run where none is, makes it fail before connecting (an unknown `--daemon` remote, a malformed id): discovery ends at 127.0.0.1:42137 whatever HOME says, so an isolated HOME alone still reaches a daemon the developer runs there. Reason: a smoke test with a scratch HOME was answered by the running daemon of the user.
- Exception: a live test may call a real model or service and read a named profile from `~/.koteli` only when it is `#[ignore = "<what it calls and spends>"]`, runs only with `--ignored`, refuses at once with the reason when its profile, key, or price is missing (never a scripted fallback), caps its spend, and never prints or writes a key. Reason: real-model evaluation needs real calls, and the gate never runs ignored tests.
- Every behavior change gets a direct success and a direct failure assertion, each seen failing once without the change (test first, or against a deliberately broken implementation) so it cannot pass vacuously. State transitions, project paths, protocol compat, and persisted-schema migrations get exhaustive/table-driven coverage. No vanity coverage percentage.
- No deterministic assertions on LLM output quality, generation patterns, or external latency.
- Order of work: regression test with a test-only fake or local fixture → deterministic implementation that passes with no remote provider → only then a real provider. Fakes are named for their behavior, replace only what the test does not claim to verify, and live under `#[cfg(test)]` or `test_support`: NEVER declare `Mock*` types in production code (`scripts/check_dependency_boundaries.py` checks this in `crates/infrastructure` only).
- CLI: assert the exit category and parseable stdout through the fake gateway or real-binary smoke tests.
- NEVER run `terminal_acceptance` as a routine test. Reason: it is a Windows-only real-daemon ConPTY suite that costs minutes per run; when it is needed, use [run-terminal-acceptance](../skills/run-terminal-acceptance/SKILL.md).
- A test that counts log events with a thread-local subscriber (`tracing::subscriber::set_default`) keeps a second `Dispatch` registered while it counts. Reason: while only one dispatcher is registered, tracing-core caches a callsite interest from whichever thread reaches it first, so another test thread with no subscriber makes it never.
