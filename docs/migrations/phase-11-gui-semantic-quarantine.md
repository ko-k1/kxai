# Phase 11: GUI isolation and semantic quarantine

Status: **Current migration contract** as of 2026-07-26.

Phase 11 is a refactoring-only checkpoint. It isolates GUI behavior from GPUI,
fixes endpoint and memory correctness, and makes the experimental semantic API
honest. It does not add a GUI feature or implement semantic analysis.

## GUI ownership

`apps/gui/src/model.rs` owns ordinary Rust state, actions, effects, input
editing, bounded event retention, and reducer behavior. It has no GPUI, Tokio,
filesystem, environment, or client dependency.

`apps/gui/src/gateway.rs` is the typed daemon boundary. A connected gateway
owns the complete `DaemonEndpoint` and its `DaemonClient`; list, submit, cancel,
retry, and event subscription all reuse that active client. Manual connections
therefore cannot fall back to project/default discovery during submission.

`apps/gui/src/app.rs` translates GPUI callbacks into actions and executes
effects. Connection generations reject stale asynchronous completion, and a
watch cancellation signal ends superseded event forwarders.

## Bounded state and visible failures

- Event forwarding uses a 256-item Tokio channel.
- Retained GUI event history is limited to 200 entries.
- In-progress reasoning retention is limited to 800 characters.
- Stream closure and connection, refresh, submit, cancel, and retry failures
  are retained in model state and rendered.
- Submit and manual-connect fields share the same Unicode-safe `TextEdit`
  reducer path.

## Experimental semantic crate

`kxai-semantic` is now a non-publishable workspace member so ordinary workspace
checks compile and test it. It remains disconnected from every production
package.

The in-memory graph and symbol-table collections are real data structures.
Parser, incremental parser, query, file indexing, changed-file analysis,
impact analysis, and cache serialization remain unsupported. They now return
`ExperimentalError::NotImplemented` instead of copied source or empty success
values.

## Breaking Rust API changes

- GUI state previously exposed directly on the GPUI `App`; callers now work
  through `GuiModel`, `Action`, `Effect`, and `DaemonGateway`.
- Semantic parser and index placeholder methods now return
  `ExperimentalResult<T>`. Callers must handle `NotImplemented`.
- `kxai-semantic` participates in workspace commands, but production packages
  must not add it as a dependency.

These breaks intentionally remove misleading or unsafe internal contracts.
There is no wire, persisted-data, or command-line format change.

## Verification

Signed off on Windows on 2026-07-26:

- `cargo test -p kxai-gui --lib`: 10 passed;
- `cargo test -p kxai-semantic`: 6 passed across 2 suites;
- `cargo test --workspace`: 640 passed, 3 ignored, across 32 suites;
- `cargo check --workspace --all-targets`;
- `cargo check -p kxai-gui --all-targets`;
- `cargo clippy --workspace --all-targets -- -D warnings`;
- `cargo fmt --all -- --check`;
- `python scripts/check_dependency_boundaries.py`;
- `git diff --check`.

The only toolchain notice is the existing upstream future-incompatibility
report for `proc-macro-error2 v2.0.1`.
