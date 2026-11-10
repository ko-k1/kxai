---
description: Correctness, client-UI, comment, and test rules for Rust code that fmt, Clippy, and CI do not enforce.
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

## I/O and security

- Project-relative paths and process workdirs go through the shared project path policy (validated in `koteli-core`, resolved by `ProjectPathResolver`), never ad-hoc joins. Reason: it is the path security boundary ([security model](../../docs/core/security-model.md)).
- Durable files are replaced via temp file → flush → sync → rename, with recovery.
- Secrets are redacted at log and DTO boundaries and never stored in public DTOs.

## TUI and GUI

- TUI: dim a block with `Modifier::DIM`; replacing span foregrounds with `theme().muted` strips its syntax and markdown colours. Leave an already-muted thought rail at its default colour: `Modifier::DIM` on it makes the rail disappear.
- TUI: `handle_key` and every per-mode `on_key` return `true` to quit the app, not to mean the key was consumed; a sub-handler's consumed flag must map to `false`.
- GUI: a completion or command list mirrors the TUI picker — rendered above the composer, Up/Down move a wrapping highlight, Tab completes, and Esc trims the command before it stops a turn.

## Comments

- Comments explain why, not what: `// WHY:` / `// SAFETY:` / `// INVARIANT:` on state transitions, scheduler/event/protocol decisions, capability checks, migration/compat handling, bounds and saturation paths. `///` on all public items.

## Tests

Suite catalog, CI layers, and what each kind of check proves: [testing strategy](../../docs/quality/testing-strategy.md).

- Tests are hermetic and own everything they touch: `tempfile::TempDir` or in-memory stores, the `mock` provider (`OfflineBackend`) or a local fixture server, and any listener or process they start, on an OS-assigned port. Never real LLM keys, external services, hardcoded ports or paths, or the user's daemon or `~/.koteli` — give any process you spawn that could reach them its own `HOME` and `USERPROFILE`.
- Every behavior change gets a direct success and a direct failure assertion, each seen failing once without the change (test first, or against a deliberately broken implementation) so it cannot pass vacuously. State transitions, project paths, protocol compat, and persisted-schema migrations get exhaustive/table-driven coverage. No vanity coverage percentage.
- No deterministic assertions on LLM output quality, generation patterns, or external latency.
- Order of work: regression test with a test-only fake or local fixture → deterministic implementation that passes with no remote provider → only then a real provider. Fakes are named for their behavior, replace only what the test does not claim to verify, and live under `#[cfg(test)]` or `test_support`: NEVER declare `Mock*` types in production code (`scripts/check_dependency_boundaries.py` checks this in `crates/infrastructure` only).
- TUI: reducer tests dispatch `Action -> state + Effect` without a terminal or daemon; view tests render into ratatui test buffers. Bounded chat tests produce and receive concurrently (never fill a full turn before receiving). Test a terminal-output change by replaying frame diffs against a non-blank previous frame on both the per-cluster and the per-code-point terminal model (`runtime/terminal_model.rs`): a diff from a blank screen hides trailing-cell bugs.
- Client fixtures: build each from its source's real wire form. Graph cards send `AgentId` as `Display` (`agent-<uuid>`) but events send its serde form (a bare uuid); one id on both sides hid a dashboard that dropped every live event.
- CLI: assert the exit category and parseable stdout through the fake gateway or real-binary smoke tests.
- NEVER run `terminal_acceptance` as a routine test. Reason: it is a Windows-only real-daemon ConPTY suite that costs minutes per run; when it is needed, use [run-terminal-acceptance](../skills/run-terminal-acceptance/SKILL.md).
