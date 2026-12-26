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
- Dropping a future does not stop work it gave `spawn_blocking` or a thread: hold a guard across the await whose `Drop` raises a flag the blocking loop checks, and test that dropping the future ends the work. Reason: a stopped turn left its command running, the turn waited 10 s for it, and the runtime could not shut down.

## I/O and security

- Project-relative paths and process workdirs go through the shared project path policy (validated in `koteli-core`, resolved by `ProjectPathResolver`), never ad-hoc joins. Reason: it is the path security boundary ([security model](../../docs/core/security-model.md)).
- Durable files are replaced via temp file → flush → sync → rename, with recovery.
- Secrets are redacted at log and DTO boundaries and never stored in public DTOs.
- Never let a `select!` arm or a timeout drop a `DaemonClient` call between its request and its answer: the answer stays on the shared connection and the next call fails with `response ID mismatch`. Finish the call, or give it a connection of its own, as attach and side questions have. Reason: a chat that dropped its stop request once the turn ended failed its next request and exited 1.

## Comments

- Comments explain why, not what: `// WHY:` / `// SAFETY:` / `// INVARIANT:` on state transitions, scheduler/event/protocol decisions, capability checks, migration/compat handling, bounds and saturation paths. `///` on all public items.

## Tests

Suite catalog, CI layers, and what each kind of check proves: [testing strategy](../../docs/quality/testing-strategy.md). TUI and GUI tests have rules of their own: [clients](clients.md#tests).

- Tests are hermetic and own everything they touch: `tempfile::TempDir` or in-memory stores, the `mock` provider (`OfflineBackend`) or a local fixture server, and any listener or process they start, on an OS-assigned port. Never real LLM keys, external services, hardcoded ports or paths, or the user's daemon or `~/.koteli` — give any process you spawn that could reach them its own `HOME` and `USERPROFILE`.
- A CLI test of a command that needs a daemon, run where none is, makes it fail before connecting (an unknown `--daemon` remote, a malformed id): discovery ends at 127.0.0.1:42137 whatever HOME says, so an isolated HOME alone still reaches a daemon the developer runs there. Reason: a smoke test with a scratch HOME was answered by the running daemon of the user.
- Exception: a live test may call a real model or service and read a named profile from `~/.koteli` only when it is `#[ignore = "<what it calls and spends>"]`, runs only with `--ignored`, refuses at once with the reason when its profile, key, or price is missing (never a scripted fallback), caps its spend, and never prints or writes a key. Reason: real-model evaluation needs real calls, and the gate never runs ignored tests.
- Every behavior change gets a direct success and a direct failure assertion, each seen failing once without the change (test first, or against a deliberately broken implementation) so it cannot pass vacuously. State transitions, project paths, protocol compat, and persisted-schema migrations get exhaustive/table-driven coverage. No vanity coverage percentage.
- To see many cases fail, make one temporary build whose breaks are picked by an environment variable, run each break against its own test in parallel, then put the real files back and compare their checksums. Reason: a build with the whole behaviour off stops each test at its first assertion, and a build per break costs a minute each; 15 breaks took one build and 18 s.
- A behavior that depends on a Cargo feature of a dependency is declared in the root `Cargo.toml` and tested on a daemon built alone, as the end-to-end tests build it, and JSON arguments are compared as values, never as text. Reason: `cargo test --workspace` unifies features, so GPUI turned on `serde_json/preserve_order` for every test while the shipped `kotelid` sorted each tool's arguments by name, and a model lost its offset.
- Before a client fix that rests on what the daemon answers (an undo, a stop, a retry), drive the real daemon once and write the fake to answer as it did, in its order: it answers `cancel_turn` only after the turn's stream ended, and it drops a turn stopped before any tool call completed. Reason: a fake written from the reviewer's reading answers as the reviewer assumes, so the test passes on the very assumption the fix depends on; one that answered at once hid a dropped request.
- Before you change a check that judges text a model writes (a command, a path, an answer), run the old and the new version over the commands kept in `~/.cache/koteli-runs`, where that folder exists, and read every one they judge differently. Reason: the table tests of a new command check all passed while it refused a harmless command of a real turn that the old check let run.
- No deterministic assertions on LLM output quality, generation patterns, or external latency.
- Order of work: regression test with a test-only fake or local fixture → deterministic implementation that passes with no remote provider → only then a real provider. Fakes are named for their behavior, replace only what the test does not claim to verify, and live under `#[cfg(test)]` or `test_support`: NEVER declare `Mock*` types in production code (`scripts/check_dependency_boundaries.py` checks this in `crates/infrastructure` only).
- CLI: assert the exit category and parseable stdout through the fake gateway or real-binary smoke tests.
- NEVER run `terminal_acceptance` as a routine test. Reason: it is a Windows-only real-daemon ConPTY suite that costs minutes per run; when it is needed, use [run-terminal-acceptance](../skills/run-terminal-acceptance/SKILL.md).
- A test that counts log events with a thread-local subscriber (`tracing::subscriber::set_default`) keeps a second `Dispatch` registered while it counts. Reason: while only one dispatcher is registered, tracing-core caches a callsite interest from whichever thread reaches it first, so another test thread with no subscriber makes it never.
