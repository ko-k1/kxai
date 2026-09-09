# Phase 9 CLI adapter migration

Status: **Current migration contract** as of 2026-07-26.

Date: 2026-07-26

Phase 9 makes `kxai` a tested terminal adapter over application services and
the typed daemon client. It does not add an agent-inspection RPC or another
runtime implementation.

## Architecture

The binary entry point now only parses `Cli`, initializes process logging,
calls the library dispatcher, prints one categorized error, and returns its
stable exit status.

Command handlers depend on small gateways:

- `DaemonGateway` adapts `DaemonClient` for task, agent, status, and event
  operations;
- `LocalGateway` adapts `DaemonApplication` and owns `DaemonRuntime` shutdown;
- `TaskGateway`, `ChatGateway`, `StatusGateway`, `AgentGateway`, and
  `EventGateway` are fakeable command-side boundaries.

Self-contained task creation and `task create --connect` use the same flow:

1. validate and map `TaskCreateArgs` once;
2. subscribe to all events before submission;
3. submit through `TaskGateway`;
4. filter the stream by the returned typed `TaskId`;
5. wait with the same timeout and terminal-state rules;
6. render text or JSON;
7. shut down the local runtime on both success and failure.

Subscribing before submission closes the fast-completion race. Events for
other tasks are ignored. A closed stream, retention gap, disconnect, or wait
timeout is not reported as successful completion.

CLI chat resolves configuration, provider status, backend, and tools through
the same application bootstrap and `LocalGateway`. `kxai start`, task, and
chat paths explicitly shut down their owned runtime even when their main loop
fails.

## Configuration

The CLI no longer has a provider/config resolver of its own.
`initialize_runtime[_at]` converts CLI overrides to
`DaemonConfigOverrides`, then calls the application-owned
`load_daemon_config` and `bootstrap_daemon_runtime` used by `kxaid`.

The precedence is therefore identical:

1. CLI overrides;
2. `.kxai/kxai.toml`;
3. `.kxai/.env` and process environment/provider-specific keys;
4. application defaults, including the offline `mock` provider.

`--connect` sends task submission fields to an already configured daemon.
Runtime/provider startup flags combined with `--connect` now fail explicitly
instead of appearing to reconfigure the running daemon.

## Output contract

`--output text` is the default. `--output json` is global and supported by
non-interactive commands.

- list/status/config/result commands emit one pretty JSON document followed by
  a newline;
- `trace` and `log` emit one serialized `EventRecord` per line (NDJSON);
- task creation suppresses live human event text in JSON mode and emits one
  final result document;
- API keys are redacted in both text and JSON config output;
- `chat` and `start` reject JSON with an unsupported-operation error.

Table rendering is pure, deterministic, terminal independent, and safe for
empty or ragged rows. Errors are written to stderr; structured stdout remains
parseable.

## Exit statuses

| Status | Category | Examples |
|---:|---|---|
| 0 | success | completed command or valid no-op |
| 1 | internal | malformed daemon result, invariant or I/O failure |
| 2 | invalid input | malformed ID/path/config or coded invalid/not-found RPC |
| 3 | unavailable | daemon disconnect, event gap, timeout |
| 4 | unsupported | `agent inspect`, JSON for an interactive command |
| 5 | operation failed | task failure, conflict, permission/provider rejection |

Typed daemon `ProtocolErrorCode` values now survive
`DaemonClient::response_result`. The CLI maps them without classifying a
daemon-reported invalid request as an internal bug. Legacy responses without a
code remain internal because their category cannot be inferred safely.

## Compatibility and required migration

Existing command and option spellings remain parseable. The following formerly
misleading success behavior is intentionally broken:

- `agent inspect` returns status 4 because the daemon has no inspect RPC;
- invalid IDs and target paths are rejected before any connection attempt;
- missing/disconnected daemons return status 3;
- failed tasks return status 5 after rendering their result;
- `--connect` rejects local runtime/provider overrides;
- stream closure before a terminal task event is an error.

Scripts that previously ignored exit status must handle the table above.
Scripts that parse human tables should use `--output json`; streaming consumers
should parse `trace`/`log` as NDJSON.

The Cargo package remains `kxai-cli`, while its installed binary target is
`kxai`. Use `cargo run -p kxai-cli -- ...` from the workspace and invoke
`kxai ...` after installation.

## Verification

Phase 9 adds parser/help snapshots, output/exit contract tests, fake-gateway
use-case tests, config-precedence tests, direct typed-error tests, and binary
smoke tests. The Windows phase gate passed:

- `cargo fmt --all -- --check`;
- `cargo check --workspace --all-targets`;
- `cargo clippy --workspace --all-targets -- -D warnings`;
- `cargo test --workspace --all-targets` — 602 tests across 16 suites;
- `cargo check -p kxai-gui`;
- `python scripts/check_dependency_boundaries.py`;
- changed-document Markdown link validation;
- `git diff --check`.

Cargo still reports only the upstream future-incompatibility notice for
`proc-macro-error2 v2.0.1`.
