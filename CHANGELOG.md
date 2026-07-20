# Changelog

## [Unreleased] — 2026-07-16

### Added
- **Isolated worker repositories** (`crates/infrastructure/src/repository.rs`, `crates/agents/src/`): Worker writes now stay in a per-worker overlay until the validation/workflow pipeline commits the resulting changes. Modified files carry their original content hash for optimistic conflict detection.
- **Fallible repository/runtime initialization** (`crates/infrastructure/src/fs_repo/`, `apps/kxaid/`): Added `try_new`, `try_create`, and `try_bootstrap_runtime` paths so application startup reports typed initialization errors while retaining the existing constructors for API compatibility.
- **Repository security regression coverage**: Added tests for path traversal, forged rollback snapshots, scoped rollback, internal-store exclusion, transactional preflight, worker isolation, capability enforcement, bounded subscribers, malformed task input, and credential redaction.
- **TUI session deletion control** (`apps/tui/src/update/chat/session_picker.rs`): The session picker now supports `d` on the selected session, followed by a `y`/`n` confirmation dialog. Deleting the active session clears the chat into a blank unsaved state.
- **WorkerAgent refactor design doc** (`docs/agents/worker-agent.md`): Documents the target split between shared tool-loop control, repository-backed worker tools, worker prompt/context assembly, runtime event reporting, and output/change tracking.
- **Shared tool loop** (`crates/core/src/tool_loop.rs`): Added reusable turn control for `ChatBackend` + `Tool` execution, including token accounting, assistant tool-call messages, unknown-tool handling, max-turn handling, and observer hooks.
- **Repository-backed worker tools** (`crates/infrastructure/src/repository_tools.rs`): Added reusable `read_file`, `write_file`, `search_files`, and `grep_code` tools backed by the `Repository` trait and task writable paths.
- **WorkerAgent tests** (`crates/agents/src/worker/tests.rs`): Added coverage for text responses, tool calls, write-scope denial, unknown tools, and output change tracking.

### Changed
- **Repository transactions and storage integrity** (`crates/infrastructure/src/fs_repo/`, `crates/infrastructure/src/sandbox/`): Commits, snapshot application, and rollback now stage changes before mutation, preserve recoverable backups, serialize conflicting filesystem operations, and recover originals when installation or commit logging fails. Content-addressed blob/tree IDs and loaded hashes are validated, and store writes use unique atomic temporary files.
- **Cancellation and subscriber backpressure** (`crates/core/src/`, `crates/shared/src/task.rs`, `apps/kxaid/`): Explicit cancellation is accepted from every non-final task state, removes queued work, sends shutdown to running/coordinator agents, cascades to coordinator-owned sub-tasks, and is serialized against the commit boundary. Slow or disconnected event subscribers are removed instead of accumulating dropped events, and malformed subscription filters are rejected.
- **Task request validation** (`apps/kxaid/src/task_service.rs`): Task parameters now reject malformed, oversized, escaping, or internal-store targets instead of silently filtering values; `retry_limit` is applied to the task budget and task listings are deterministic.
- **Development tracking** (`dev/tasks.md`, `dev/progress.md`, `dev/status.md`, `docs/INDEX.md`): Added T-027 for the WorkerAgent refactor and recorded the non-GUI workspace test gate.
- **Worker agent implementation** (`crates/agents/src/worker/`): Replaced the large `MockWorkerAgent` module with `WorkerAgent` split into prompt/context assembly, `SamplingBackend` adapter, event observer, and change tracking modules. A `MockWorkerAgent` alias remains for compatibility.
- **Conversational agent loop** (`crates/core/src/chat.rs`): Migrated chat processing onto the shared tool loop while preserving chat events and destructive-tool confirmation behavior.

### Fixed
- **Repository boundary escapes and destructive rollback**: Repository paths now reject absolute paths, parent traversal, symbolic-link traversal, root-as-file access, and `.kxai/store`; full snapshots exclude the internal store. Rollback trusts repository-owned snapshot metadata and only removes newly introduced files inside the original snapshot scope.
- **Capability deny-default bypass** (`crates/agents/src/factory.rs`, `crates/infrastructure/src/capability.rs`): Empty capability sets no longer unwrap to unrestricted repository access. Change proposals are checked per action and can only be committed by the enforcer that authorized them.
- **Credential exposure over daemon RPC** (`crates/shared/src/protocol.rs`, `apps/kxaid/`, `apps/tui/`): Resolved daemon/profile API keys are no longer serialized to clients; local TUI provider setup resolves credentials from local configuration or environment variables.
- **Daemon/runtime cleanup and response consistency**: Task detail kinds no longer contain debug quotes, missing task cancellation returns a not-found error, agent mailboxes no longer leak after task completion/cancellation, connection-owned subscriptions are unregistered on disconnect, lagged fan-out continues, and response write failures close the connection cleanly.

## [0.0.10] — 2026-05-16

### Fixed
- **`DaemonConfig` missing `llm_api_key` field** (`apps/kxaid/src/config.rs`): The `DaemonConfig` struct did not include `llm_api_key: Option<String>`, so writing `llm_api_key = "..."` in `kxai.toml` was silently ignored by serde (unknown field dropped). Added the field and merged it into the brain creation chain: `cli.llm_api_key.or(file_config.llm_api_key)`.
- **3 dead-code config fields never merged** (`apps/kxaid/src/config.rs`): `port`, `workers`, `llm_temperature` were parsed from `kxai.toml` but never applied — CLI defaults always won. Changed to `file_config.{field}.unwrap_or(cli.{field})` so kxai.toml values take effect. Removed all `#[allow(dead_code)]` annotations.
- **`llm_provider` merge logic fragile** (`apps/kxaid/src/main.rs`): Used `if cli.llm_provider == "mock" && file_config.llm_provider.is_some()` heuristic that couldn't distinguish clap's default from explicit `--llm-provider mock`. Changed `Cli.llm_provider` from `String` with `default_value = "mock"` to `Option<String>`, merge: `cli.llm_provider.or(file_config.llm_provider).unwrap_or("mock")`.
- **All 4 provider paths silently accept empty API keys** (`apps/kxaid/src/main.rs`): `opencode`, `anthropic`, `gemini`, and the generic `OpenAiCompatibleBrain` path all used `resolve_api_key(...).unwrap_or_default()` — empty string → no `Authorization` header → 401 at runtime. Changed to `ok_or_else(|| anyhow!("...Provide --llm-api-key, set {PROVIDER}_API_KEY..."))?` — fails at daemon startup with a clear error message. Matches CLI behavior from `init.rs`.
- **Empty string `Some("")` bypasses key resolution** (`apps/kxaid/src/main.rs`, `apps/cli/src/commands/init.rs`): `KXAI_LLM_API_KEY=""` env or `llm_api_key = ""` in kxai.toml produced `Some("")`. `resolve_api_key` checked `cli_key.or_else(...)` where `cli_key` was `Some`, so the `.filter(|k| !k.is_empty())` inside the closure never ran. Added `.filter(|k| !k.is_empty())` on `cli_key` before `.or_else()` in all 3 resolve functions (daemon `resolve_api_key`, CLI `resolve_api_key`, CLI `resolve_opencode_key`).
- **`DaemonConfig::load` signature**: Changed `&PathBuf` to `&Path` (idiomatic, accepts both `&PathBuf` and `&Path`).

### Added
- **Auto-generated config template** (`apps/kxaid/src/main.rs`): `generate_config_template()` writes a commented-out `.kxai/kxai.toml` on daemon first start — all fields documented, never overwrites existing file. Users discover available options without reading source.
- **`opencode-zen` provider preset**: Base URL `https://opencode.ai/zen/v1`, model `big-pickle`. Added to daemon and CLI `PROVIDER_PRESETS`, config template, and `--llm-provider` help text. Uses standard `OpenAiCompatibleBrain` — any `OPENCODE_ZEN_API_KEY` env var or `llm_api_key` in kxai.toml works.

### Changed
- **`PROVIDER_PRESETS` destructuring** (`apps/kxaid/src/main.rs`): Changed from tuple destructuring `(preset_base_url, preset_model)` to full `preset` reference — preserves `needs_key` field for conditional startup validation. All values use `preset.map(|p| p.field).unwrap_or(default)`.
- **`lm-studio` preset `_needs_key` renamed to `needs_key`**: Matches CLI's `ProviderDefaults` naming convention. Field now actively read at startup.
- **Config + daemon data consolidated under `.kxai/`**: All kxaid state now lives in a single `.kxai/` directory at project root. Config file moved from `kxai.toml` → `.kxai/kxai.toml`. Blob store moved from `.kxai-store/` → `.kxai/store/`. Port file already at `.kxai/daemon.json` (unchanged). All 6 source locations updated across discovery, daemon config, CLI init, CLI config, fs_repo, and docs.

## [0.0.9] — 2026-05-16

### Removed
- **`KXAI_LIB_SEARCH_PATH` build gate**: `crates/shared/build.rs` no longer reads or validates this env var. No native libraries are linked anywhere in the workspace. `cargo build --workspace --exclude kxai-gui` now succeeds with zero env vars.
- **`kxai-semantic` from workspace members**: Stub crate with no code, no tests, and no dependents. Removed from root `Cargo.toml`.
- **`.kxai/config.toml` convention**: Config file location changed to `kxai.toml` at project root (daemon and CLI).

### Changed
- **Config file moved to `kxai.toml`**: `apps/kxaid/src/config.rs` now reads `project_root/kxai.toml` instead of `.kxai/config.toml`. `apps/cli/src/commands/init.rs` added `FileConfig` struct + `resolve_config()` — CLI runtime merges `kxai.toml` values with CLI args (CLI args take priority).
- **`CommandValidationPipeline` gracefully degrades without `cargo`**: `crates/infrastructure/src/validation.rs` probes for `cargo` at construction. When absent, `TypeCheck`, `Lint`, and `Tests` checks return `passed: true` with a "cargo not available on PATH, skipping" message instead of failing.
- **`dev/status.md`**: Build/test commands simplified — `cargo build --workspace --exclude kxai-gui` and `cargo test --workspace --exclude kxai-gui`. No env var gymnastics.
- **`dev/tasks.md`**: T-011 through T-015 (sandbox) and T-017 (isolation) marked done.

### Added
- **Content-addressable sandbox** (`crates/infrastructure/src/sandbox/`):
  - `ContentStore` trait + `FsContentStore` — blake3-addressed blob store, flat `.blob` directory, content dedup by hash.
  - `TreeStore` trait + `FsTreeStore` — canonical sorted JSON tree hashed to `TreeId`, `diff()` returns added/removed/modified entries with old/new `BlobId`s.
  - `SnapshotStore` trait + `FsSnapshotStore` — `snapshot(scope)` walks files, `apply(tree_id)` restores atomically, `commit()` creates permanent references in a chain, `rollback()` restores original base_path. All files written to temp then `fs::rename` (atomic/crash-safe).
- **`CapabilityEnforcer`** (`crates/infrastructure/src/capability.rs`): Wraps `Arc<dyn Repository>`, checks `ResourcePattern + Action` on read/write/delete before delegating.
- **Atomic writes in `FilesystemRepository`**: `write_file` and `commit` use `write-to-temp → fs::rename` pattern. Temp files are `{target}.kxai-tmp`.
- **Real rollback in `FilesystemRepository`**: `rollback()` now restores files from content store and cleans up orphaned files. No longer a stub.
- **`MockWorkflowDriver::with_capabilities()`**: Constructor that wraps repository in `CapabilityEnforcer` for per-agent permission control.
- **Docs reorganized into subdirectories**: `vision/`, `architecture/`, `core/`, `agents/`, `quality/`, `operations/` — all cross-references updated across 29 files.
- **`docs/workflow.md` condensed**: Removed ASCII diagrams and embedded code while preserving all meaning-critical content.

### Fixed
- **`CommandValidationPipeline` tests**: `semantic_validation_rejects_out_of_scope_change` and `security_validation_rejects_forbidden_pattern` now use `CommandValidationPipeline::new()` directly (no `cargo` subprocess needed for pure-logic tests).
- **`resolve()` handles non-existent parent directories**: When writing a file to a path whose parent directory doesn't exist yet, `resolve()` now falls back to a structural prefix check instead of failing. Previously, `write_file` to a new subdirectory would fail because `canonicalize()` on the non-existent parent returned an error.

### Added
- **Sandbox integration tests** (`crates/infrastructure/src/fs_repo.rs`):
  - `sandbox_full_lifecycle`: snapshot → propose → commit → rollback → verify both files restored correctly.
  - `sandbox_capability_deny_on_real_fs`: `CapabilityEnforcer` wrapping a real `FilesystemRepository` rejects writes outside the granted `ResourcePattern`.
  - `sandbox_rollback_cleans_orphans`: rollback removes files that were created after the snapshot point.
- **19/19 tests passing** (was 16, added 3 sandbox integration tests).

### Added
- **EventRecord broadcast channel in EventBus** (`crates/core/src/event.rs`): New `record_tx` broadcast channel alongside existing `tx`. `publish()` now sends the full `EventRecord` (with id, timestamp, agent_id, reasoning, parent_id) to `record_tx` after storing in the log and broadcasting `Event`. New `subscribe_records()` method returns a `broadcast::Receiver<EventRecord>` for external consumers.
- **Real TCP cancel/retry handlers** (`apps/kxaid/src/handler.rs`): `handle_cancel_task` now parses `task_id` from params, sends `RuntimeCommand::CancelTask(task_id)`. `handle_retry_task` looks up the original task from `state.tasks`, clones it with a fresh `TaskId` and `TaskState::Pending`, and submits via `RuntimeCommand::SubmitTask`. Both return structured JSON responses with proper error handling (missing param, invalid parse, send failure, task not found).
- **Event filtering in SubscriberRegistry** (`crates/shared/src/protocol.rs`, `apps/kxaid/src/subscriber.rs`): Added `SubscribeFilter::matches()` that evaluates `kind` field ("all"|"task"|"agent") against `EventRecord` before forwarding. `spawn_fan_out()` now skips subscribers whose filter doesn't match. Filter evaluation matches existing `EventBus::events_for_task` / `events_for_agent` patterns.

### Changed
- **SubscriberRegistry now wired to EventBus** (`apps/kxaid/src/subscriber.rs`): `spawn_fan_out()` subscribes to `event_bus.subscribe_records()` and forwards every `EventRecord` to all registered TCP subscriber channels via `try_send`. Previously the per-subscriber `mpsc` channels existed but nothing wrote to them — TCP subscribers received zero events.
- **Subscriber fields renamed**: `_sender` → `sender`, `_filter` → `filter` in `Subscriber` struct — no longer underscore-prefixed since both are now in use.
- **Daemon wires fan-out** (`apps/kxaid/src/main.rs`): `subs.spawn_fan_out(&event_bus)` called after `SubscriberRegistry::new()`.
- **Capability enforcement wired into agent creation** (`crates/agents/src/factory.rs`): `AppBehaviorFactory::create_behavior()` now derives `Vec<Capability>` from `task.context_refs` — maps `File` + `ReadWrite` scope to `[Read, Write]`, `ReadOnly` scope to `[Read]`. Wraps the agent's `Arc<dyn Repository>` in `CapabilityEnforcer` before passing to `MockWorkerAgent`. Non-File or empty context_refs fall back to the raw repo (no change in behavior).
- **CLI stubs → real implementations** (`apps/cli/src/commands/`):
  - `status.rs`: connects to daemon, calls `daemon_status()`, displays running/queued tasks, total events, uptime in table.
  - `trace.rs`: `trace <id>` subscribes to task events via daemon, prints them until terminal event. `log <id>` same but with timestamps. `metrics` calls `daemon_status()`.
  - `agent.rs`: `list` calls daemon `list_agents()`. `kill <id>` calls `kill_agent()`. `inspect` remains a stub (no RPC exists).
  - `config.rs`: `show` reads `kxai.toml` via `discovery::find_project_root()` and displays parsed table. `validate` checks TOML parse validity.
- **`AgentId::FromStr` impl** (`crates/shared/src/id.rs`): same `"agent-"` prefix stripping pattern as `TaskId` — enables `agent_id.parse()` in CLI and client code.
- **Real LLM provider support for daemon** (`apps/kxaid/src/main.rs`):
  - Added `ProviderDefaults` + `PROVIDER_PRESETS` (12 providers) with per-provider default base URLs and models
  - Added `resolve_api_key()` helper — fallback chain: `--llm-api-key` → `{PROVIDER}_API_KEY` env → `KXAI_LLM_API_KEY` env
  - Added native `AnthropicBrain` and `GeminiBrain` branches for correct wire protocol handling
  - Daemon catch-all now looks up provider presets for base_url/model instead of hardcoded OpenAI defaults
  - `kxaid --llm-provider anthropic` now works natively (previously fell through to wrong brain type)
  - All 12 providers supported: openai, anthropic, gemini, deepseek, groq, lm-studio, ollama, openrouter, z-ai, 302-ai, opencode, opencode-proxy
- **Config-driven sandbox blob size limit** (`crates/infrastructure/src/sandbox/`):
  - `SandboxConfig` struct in new `sandbox_config.rs` — parsed from `[sandbox]` section in `kxai.toml` (`max_blob_size` field, `Option<u64>`)
  - `FsContentStore::new()` accepts `max_blob_size: Option<u64>`, checks in `store_blob()` before writing — returns `RepoError::BlobTooLarge` when exceeded
  - `FilesystemRepository::create()` accepts `Option<SandboxConfig>`, passes through to blob store
  - Both daemon (`DaemonConfig`) and CLI (`FileConfig`/`CliConfig`) parse the `[sandbox]` section and thread it through to repository creation
  - No `[sandbox]` in config = no limit enforced (backward compatible)

## [0.0.8] — 2026-05-16

### Removed
- **28 empty sub-directories**: Removed all empty planned-module scaffolding under `crates/*/` (agents/backend, agents/frontend, agents/planner, agents/reviewer, agents/tester, apps/*, core/agent, core/event, core/memory, core/message, core/runtime, core/scheduler, core/task, infrastructure/*, semantic/*, shared/*). Actual source code lives in `crates/*/src/` files, not separate directories.
- **`apps/coordinator/`**: Deleted entirely. Its functionality (submit task + wait for completion) was already fully duplicated in `apps/cli/src/commands/task.rs:handle_task_create_self_contained()` and `apps/kxaid/src/main.rs`. The `AppBehaviorFactory` and `create_brain` were also duplicated.
- **`chatlog.txt`**: Stale 2563-line AI chat log from early development.
- **`scripts/cc-wrapper`**: Linux bash script, unused on Windows.
- **Root `src/`**: Empty stub directory.

### Changed
- **Workspace `Cargo.toml`**: Version bumped to `0.0.8`.
- **`crates/semantic/`**: Populated with real module stubs — `parser.rs` (AST parsing interface), `symbols.rs` (SymbolTable), `graph.rs` (DependencyGraph, CallGraph, OwnershipGraph, TraitImplGraph), `indexing.rs` (SemanticIndex + ImpactAnalysis). Interfaces aligned with `docs/semantic-indexing.md`.
- **`crates/agents/src/factory.rs`**: New shared module. `AppBehaviorFactory` moved from both `kxaid/main.rs` and `cli/init.rs` into a single definition here. Both binaries now import from `kxai_agents::factory`.
- **`apps/kxaid/src/main.rs`**: Replaced inline `AppBehaviorFactory`/`BehaviorFactory` impl with import from `kxai_agents::factory`. Removed `StdArc` alias — now uses `Arc` directly.
- **`apps/cli/src/commands/init.rs`**: Replaced inline `AppBehaviorFactory` with import from `kxai_agents::factory::AppBehaviorFactory`.
- **`apps/kxaid/src/subscriber.rs`**: Switched from `mpsc::unbounded_channel()` to `mpsc::channel(1024)` — prevents OOM from slow subscribers.
- **`crates/core/src/event.rs`**: EventBus `publish()` now logs a warning via `tracing::warn!` when `tx.send()` fails (zero active subscribers).
- **`crates/core/src/scheduler.rs`**: `calculate_priority()` now includes age weight from `chrono::Utc::now() - task.created_at` — stale tasks get priority boost up to +999.
- **`crates/infrastructure/src/fs_repo.rs`**: `walk_files()` converted from recursive to iterative stack-based traversal — prevents stack overflow on deep directory trees.
- **`docs/project-structure.md`**: Tree diagram updated to match current flat module layout. App list reflects actual binaries (`kxaid`, `cli`, `tui`, `gui`). Key design rules and dependency diagram updated.
- **`dev/tasks.md`**: T-006 (dead code cleanup) marked done. T-001 updated (fan_out removed). T-010 marked partial (project-structure.md synced).
- **`dev/status.md`**: GUI build status updated. Known gaps refreshed with bounded channel rate-limiting note.

### Fixed
- **GUI crash on startup**: `apps/gui/src/app.rs` `cx.spawn()` ran on gpui's executor (no Tokio runtime), so `DaemonClient::connect()` → `TcpStream::connect()` → `Handle::current()` panicked with "there is no reactor running". Fixed by creating and entering a `tokio::runtime::Runtime` in `main.rs` before the gpui event loop, making the Tokio runtime available to all gpui-spawned tasks.
- **All 14 compiler warnings eliminated**:
  - `kxai-gui`: Removed unused `ACCENT_PURPLE`, `BORDER_FOCUS` from `theme.rs`
  - `kxai-tui`: Removed unused `running_count` field from `App`
  - `kxai-cli`: Removed `JsonOutput`, `print_json`, `print_key_value`, `SummaryBuilder` from `format.rs`
  - `kxaid`: Removed unused `send_event` fn, `fan_out` method; prefixed unused fields with `_`/`#[allow(dead_code)]`
  - `kxai-semantic`: Added `#[derive(Clone)]` to `SourceSpan`, removed unused `Range` import, prefixed unused `old_source` param

### Added
- **gpui GUI** (`apps/gui/`): Native desktop app with dark theme (github-dark palette). `App` model with `Nav` enum (TaskList/TaskDetail/Submit) and `DaemonState` (Disconnected/Connecting/Connected). Async daemon connect via `kxai-client`, event subscription via `mpsc` channel, `WeakView<App>` callback pattern for `'static` closures. Views: task list table, task detail with event log + Cancel/Retry, submit form placeholder, disconnected/connecting splash. Uses gpui 0.2 from crates.io, opens 1024×720 window.
- **ratatui TUI** (`apps/tui/`): Terminal dashboard with `App` state machine (`Mode` enum: TaskList/TaskDetail/Submit). Async daemon connect/subscribe with `mpsc` event channel, 5-second auto-refresh timer. Keyboard navigation: `j/k` scroll, `Enter` detail, `Esc` back, `r` refresh, `c` cancel, `t` retry, `q`/`Ctrl-C` quit. Dark theme render with task table (ID/Desc/Kind/State/Created), detail panel with info + 100-event log, status bar with connection indicator + key hints, centered disconnect splash. Crossterm raw mode + alternate screen.
- **`FromStr` for `TaskId`**: Added `FromStr` impl to `kxai_shared::id::TaskId` — strips optional `"task-"` prefix, parses inner UUID. Required by GUI and TUI for `task.id.parse::<TaskId>()`.
- **HTTP dashboard** (`apps/kxaid/src/http.rs`): Axum 0.8 REST server with 7 endpoints — `GET /` (SPA), `GET/POST /api/tasks`, `POST /api/tasks/{id}/cancel`, `POST /api/tasks/{id}/retry`, `GET /api/status`, `GET /api/events` (SSE). Bridges EventBus broadcast channel to SSE for live event streaming.
- **SPA dashboard** (`apps/kxaid/web/index.html`): Dark-themed single-page app with sidebar task list + filter, detail panel with live event log, Cancel/Retry buttons, submit modal, SSE for real-time updates, periodic status refresh.
- **`DaemonState::tasks` field**: Exposes the runtime's `Arc<RwLock<HashMap<TaskId, Task>>>` to both TCP and HTTP handlers.
- **Daemon `--http-port` flag**: Optional HTTP server on configurable port. Start with `kxaid --http-port 8080`, open `http://127.0.0.1:8080`.
- **Project dev tracking** (`dev/`): `INDEX.md` (directory manifest), `tasks.md` (10 active + 4 backlog tasks), `status.md` (live project snapshot), `progress.md` (comprehensive progress by work stream).
- **`tower-http` workspace dependency**: CORS middleware for HTTP dashboard.

### Changed
- **Workspace `Cargo.toml`**: Added `apps/gui`, `apps/tui` to workspace members. Added `axum`, `tower-http` workspace deps.
- **`apps/kxaid/Cargo.toml`**: Added `axum`, `tower-http`, `futures` dependencies.
- **`apps/kxaid/src/handler.rs`**: Added `tasks: Arc<RwLock<HashMap<TaskId, Task>>>` field to `DaemonState`.
- **`apps/kxaid/src/main.rs`**: Extracts `tasks_arc()` from runtime, passes to DaemonState. Replaces HTTP placeholder with real server spawn on `--http-port`. Clean abort on shutdown.
- **CLI stubs**: `task list` auto-detects daemon with graceful fallback; `cancel`/`retry`/`status` attempt daemon connection.

### Fixed
- **Unused import warnings**: Removed unused `AsyncWriteExt`, `RuntimeCommand`, `AnthropicBrain`, `GeminiBrain` imports across daemon and CLI.

## [0.0.6] — 2026-05-15

### Added
- **CLI module structure**: New `apps/cli/src/commands/` (init, task, agent, start, config, status, trace) and `apps/cli/src/output/` (format) subdirectories following `docs/project-structure.md`.
- **`RuntimeCommand::CancelTask(TaskId)`**: New command variant on `Runtime` for cancelling running tasks.
- **`Runtime::tasks_arc()` / `Runtime::running_agents_arc()`**: Public accessors exposing shared state Arcs for CLI introspection.
- **`EventBus::events_for_task()` / `EventBus::events_for_agent()`**: Filter methods returning events scoped to a specific task or agent.
- **`Scheduler::queued_tasks()`**: Peek method returning cloned list of queued tasks without consuming from the priority queue.
- **`kxai task create`**: Self-contained single-process task submission — validates targets, initializes runtime, streams live event stream to console, prints results table, shuts down cleanly.
- **`kxai start`**: Daemon mode with 30s heartbeat ticks and ctrl-c shutdown.
- **`kxai config show` / `kxai config validate`**: Configuration introspection with provider listing.
- **Output formatting**: `print_table()`, `print_json()`, `print_key_value()`, `SummaryBuilder` in `apps/cli/src/output/format.rs`.

### Changed
- **Coordinator merged into CLI**: All provider preset logic, `AppBehaviorFactory`, `create_brain()`, key resolution helpers extracted from `apps/coordinator/src/main.rs` into `apps/cli/src/commands/init.rs`. Coordinator crate removed from workspace members.
- **`apps/cli/src/main.rs`**: Rewritten from stub to full command dispatcher with clap subcommands (task, agent, start, status, trace, log, metrics, config).
- **`apps/cli/Cargo.toml`**: Added `serde`, `async-trait` dependencies and `env` feature for clap.
- **Workspace `Cargo.toml`**: Removed `apps/coordinator` from `[workspace.members]`.

### Removed
- **`apps/coordinator`**: Removed from workspace build. Provider init logic preserved in `apps/cli/src/commands/init.rs`.

### Added
- **Daemon IPC protocol** (`crates/shared/src/protocol.rs`): Wire types for length-prefixed JSON-over-TCP — `RequestEnvelope`, `ResponseEnvelope`, `EventFrame`, `SubscribeFilter`, `DaemonInfo`, structured method params/results. String-based method dispatch for forward compatibility.
- **Client library** (`crates/client/`): `DaemonClient` with typed methods for all daemon RPCs (submit_task, list_tasks, cancel_task, retry_task, list_agents, kill_agent, daemon_status). `EventStream` for dedicated connection event subscription. Discovery via `.kxai/daemon.json` port file with directory-walking resolution. Generic length-prefixed TCP frame I/O (`transport.rs`) supporting `AsyncRead`/`AsyncWrite`.
- **Daemon binary** (`apps/kxaid/`): TCP listener on `127.0.0.1` with split-stream connection handler, `SubscriberRegistry` with event forwarder spawning per subscription, `DaemonState` shared struct. Config file support (`.kxai/config.toml`) with CLI overrides.
- **CLI `--connect` flag**: `kxai task create --connect` discovers and submits to a running daemon, opens dedicated `EventStream` connection for live events, prints results. `kxai task list` auto-detects daemon when available. `kxai task status/cancel/retry` similarly attempt daemon connection with graceful fallback.
- **`serde_json` dependency** added to `kxai-shared`.
- **`toml` workspace dependency** added for daemon config file support.

### Changed
- **Workspace `Cargo.toml`**: Added `crates/client`, `apps/kxaid` to workspace members.
- **`crates/client/src/transport.rs`**: Refactored to generic `AsyncRead`/`AsyncWrite` traits so both client and daemon share the same framing functions.
- **`apps/kxaid/src/handler.rs`**: Refactored to `tokio::io::split` TcpStream into read/write halves with `Arc<Mutex<WriteHalf>>`, enabling concurrent response and event writing.

## [0.0.5] — 2026-05-14

### Added
- **Multi-provider LLM adapter system**: Three provider families behind a shared `Brain` trait:
  - `OpenAiCompatibleBrain` — OpenAI-compatible API (OpenAI, DeepSeek, Groq, LM Studio, Ollama, OpenRouter, z.ai, 302.ai, and any provider sharing the `/chat/completions` wire format)
  - `AnthropicBrain` — Anthropic/Claude Messages API with `x-api-key` auth and `anthropic-version` header
  - `GeminiBrain` — Google Gemini AI Studio `generateContent` API with `x-goog-api-key` auth
- **`reqwest` HTTP client** (`rustls-tls`) added to `kxai-infrastructure` for all LLM provider calls
- **Coordinator `--llm-provider` CLI arg**: Selects provider at runtime (`mock`, `openai`, `anthropic`, `gemini`, `deepseek`, `groq`, `lm-studio`, `ollama`, `openrouter`, `z-ai`, `302-ai`, `opencode`, `opencode-proxy`)
- **Provider presets**: Each named provider maps to a default `base_url` and `model` — overridable via `--llm-base-url` and `--llm-model`
- **API key resolution**: Priority chain — `--llm-api-key` CLI arg → `{PROVIDER}_API_KEY` env var → `KXAI_LLM_API_KEY` env var
- **`model_name` field on `MockWorkerAgent`**: Threaded from coordinator through `BehaviorFactory`, used in `AIThinkStarted` and `AgentOutput` observability events instead of hardcoded `"mock-brain"`
- **`OpencodeBrain`** — Native adapter for `opencode serve` REST API (`POST /session/:id/message`), HTTP Basic Auth, session reuse across `think()` calls
- **Two new provider presets**: `--llm-provider opencode` (native adapter, default `http://localhost:4096`) and `--llm-provider opencode-proxy` (OpenAI-compatible via opencode-cli-proxy, default `http://localhost:18080/v1`)
- **`OPENCODE_API_KEY` env var**: Resolved with priority `--llm-api-key` > `OPENCODE_API_KEY` > `KXAI_LLM_API_KEY`

### Changed
- **`crates/infrastructure/src/llm.rs`**: Converted to `llm/mod.rs` directory module with per-adapter sub-modules (`mock.rs`, `openai_compat.rs`, `anthropic.rs`, `gemini.rs`). All existing import paths (`kxai_infrastructure::llm::*`) unchanged.
- **`AppBehaviorFactory`**: Stores `Arc<dyn Brain>` instead of `Arc<MockBrain>` to support any LLM provider
- **`MockWorkerAgent::new()`**: Accepts additional `model_name: String` parameter for observability
- **Documentation**: Updated `docs/configuration.md` (provider list, env vars, CLI flags), `docs/project-structure.md` (llm/ directory listing), and `README.md` (Stack line) to reflect opencode provider additions

## [0.0.4] — 2026-05-13

### Added
- **Explicit task descriptions and target scopes**: `Task` now carries a human-facing `description`, and file targets are expressed separately through scoped `context_refs`.
- **Scoped worker execution metadata**: `AgentOutput` now includes `latency_ms`, `model`, and `snapshot_id` so the runtime can publish richer observability events for real task execution.
- **Task-scope enforcement tests**: Added repository-level tests covering in-scope vs out-of-scope writes, plus workflow and validation tests for the Phase 2 single-agent path.

### Changed
- **Coordinator CLI task contract**: `--task` remains the human description, and repository-relative file targets are now passed explicitly with `--targets`.
- **`MockWorkerAgent` execution flow**: The worker now snapshots task target paths, reads repository content into the mock-brain context, emits `AIThinkStarted`, and writes changes only to declared writable task paths instead of always producing `generated.rs`.
- **`WorkflowDriver::complete_task()` inputs**: Workflow completion now uses the real `Task` and `SnapshotId` rather than reconstructing placeholder task metadata.
- **`MockRepository` proposal lifecycle**: Proposed changes are now stored separately and only applied on commit, matching workflow semantics more closely.

### Added
- **Rust-focused deterministic validation pipeline**: `CommandValidationPipeline` runs practical Phase 2 checks for Rust workspaces using `cargo check`, `cargo clippy`, `cargo test`, and deterministic AST/security/semantic checks.

### Fixed
- **Out-of-scope change handling**: Workflow completion now rejects changes that target paths outside the task’s writable scope before validation or commit.
- **Observability event accuracy**: Runtime `AIThinkCompleted` events now use the worker’s real token, latency, model, and reasoning data instead of placeholder values.

## [0.0.3] — 2026-05-12

### Added
- **`is_hard: bool` field on `ValidationResult`**: Each validation gate now carries an `is_hard` flag. Hard gates (AST, TypeCheck, Security, Semantic) cause immediate fatal failure; soft gates (Lint, Tests) are eligible for retry.
- **`ValidationFailed` variant on `TaskError`**: Carries `Vec<String>` reasons and `bool is_fatal` — signals retryable vs fatal failure to the runtime event loop.
- **`AIThinkStarted` / `AIThinkCompleted` variants on `Event`**: Carry `agent_id`, `task_id`, `token_usage`, `latency_ms`, `model` for observability.
- **`WorkflowResult` enum in `kxai_core::workflow`**: Three variants — `Committed(CommitId)`, `ValidationFailed { results, is_fatal }`, `Fatal(SystemError)` — replaces raw `Result<CommitId, SystemError>` return type.
- **`retry_counts` field on `Runtime`**: `Arc<RwLock<HashMap<TaskId, u8>>>` tracking per-task retry attempts.
- **Retry handling in `Runtime::handle_event()`**: On `ValidationFailed { is_fatal: false }` with retry budget remaining, transitions task to `Retry → Queued`, increments count, re-enqueues for dispatch. On hard failure or exhausted retries, transitions to `RetryExhausted`/`Failed`.
- **Per-phase event publishing in `Runtime::dispatch_pending()`**: Spawned task now publishes `AIThinkCompleted`, `CommitAccepted`, or `TaskFailed` with appropriate error details.

### Changed
- **`WorkflowDriver::complete_task()` return type**: Now returns `Result<WorkflowResult, SystemError>` — validation failures are `Ok(WorkflowResult::ValidationFailed)` rather than `Err(...)`, treating them as recoverable workflow outcomes.
- **`TaskStateMachine::can_transition_to`**: Added `(Retry, Queued) => true` transition to unblock retry re-enqueue by scheduler.

### Fixed
- **`MockValidationPipeline`**: Added `is_hard` field to all 6 `ValidationResult` literals — AST, TypeCheck, Security, Semantic are hard; Lint, Tests are soft.
- **`MockWorkflowDriver::complete_task()`**: Updated to return `WorkflowResult`. Validation failures now return `Ok(WorkflowResult::ValidationFailed { results, is_fatal })` with `is_fatal` computed from hard gate failures. Repository errors remain `Err(SystemError)`.
- **Removed unused `CommitId` import** from `MockWorkflowDriver`.

## [0.0.2] — 2026-05-12

### Fixed
- **MockRepository::write_file**: Was a no-op due to `&self` HashMap access. Changed to `RwLock<HashMap>` for interior mutability; writes now persist to in-memory store.
- **MockRepository::propose_change**: Was a no-op. Now applies `FileChange`s to the in-memory store (create/modify/delete).
- **MockWorkflowDriver::proposal_id mismatch**: `propose_change` and `commit` used different `ProposalId::new()` calls, so commit could never find the proposal. Now uses a single `proposal_id`.
- **MockWorkflowDriver::snapshot_id**: Removed unused `snapshot_id` variable that was disconnected from the agent's actual snapshot.

### Changed
- **AppBehaviorFactory**: Stores `Arc<dyn Repository>` instead of `Arc<MockRepository>` to support both mock and filesystem backends.

### Added
- **infrastructure::fs_repo::FilesystemRepository**: Real `Repository` implementation backed by `tokio::fs`:
  - `read_file`/`write_file`/`exists` via `tokio::fs` with path traversal protection
  - `glob` via recursive directory walk + `globset` pattern matching
  - `snapshot` by walking scope files and hashing content
  - `propose_change` stores proposals in memory
  - `commit` applies all `FileChange`s to disk (create dirs, write content, delete files)
  - `diff` compares file entries between two stored snapshots
  - `rollback` returns `RollbackFailed` (not yet implemented)
- **coordinator --repo-path**: New CLI argument. When set, creates `FilesystemRepository` rooted at the given path. When absent, uses `MockRepository` (existing behavior).

## [0.0.1] — 2026-05-11

### Added
- **Workspace foundation**: Root workspace `Cargo.toml` with all crate paths, workspace dependency declarations, `rust-toolchain.toml`.
- **shared/types**: Core type definitions used across all crates:
  - ID types (TaskId, AgentId, EventId, SnapshotId, ProposalId, CommitId, TraitId, InterfaceId, ResourceId)
  - Task types (TaskKind, TaskState, TaskBudget, ContextRef, ContextKind, Scope, Task struct)
  - Event system (Event enum, EventRecord, RepoSnapshot, ChangeProposal, FileChange, Conflict)
  - Message protocol (Message enum, TaskResultPayload)
  - Capability security (Capability, ResourcePattern, Action)
  - Full error hierarchy (SystemError, TaskError, AgentError, RepoError, BuildError, LLMError, ConsistencyError, CapabilityViolation, ResourceError)
- **core/task**: Task state machine with transition validation, DAG with cycle detection and topological sort, parallelizable group detection, budget enforcement.
- **core/event**: In-process EventBus using Tokio broadcast channels, event sourcing with append-only log, subscription manager with pattern matching, causality tracking.
- **core/message**: Mailbox implementation using Tokio mpsc channels.
- **core/agent**: Agent struct with role/capabilities/lifecycle, AgentState machine, AgentBehavior trait, Mailbox integration.
- **core/scheduler**: Priority queue with age weighting, topological scheduling, concurrency limiting, dependency resolution.
- **core/agent**: AgentOutput struct for execution results, BehaviorFactory trait, Agent struct now holds optional Box<dyn AgentBehavior>. Simplified AgentBehavior trait to single execute() method.
- **core/validation**: ValidationPipeline trait with 6-stage deterministic check interface (AST, TypeCheck, Lint, Security, Tests, Semantic).
- **core/workflow**: WorkflowDriver trait for post-agent validation + propose + commit orchestration.
- **core/memory**: MemoryStore trait with 4-layer hierarchy skeleton (Global, Domain, Task, Ephemeral).
- **core/runtime**: Rewritten with event bus subscription for task lifecycle, full task state machine (Pending→Queued→Running→Passed→Merged/Failed), agent execution spawning, WorkflowDriver integration.
- **infrastructure/llm**: Brain trait (async think method), MockBrain implementation.
- **infrastructure/repository**: Repository trait (read/write/snapshot/propose/commit/rollback), MockRepository implementation.
- **infrastructure/validation**: MockValidationPipeline — always passes all 6 checks (AST, TypeCheck, Lint, Security, Tests, Semantic).
- **infrastructure/workflow**: MockWorkflowDriver — validates, proposes, and commits using MockRepository.
- **agents**: MockWorkerAgent implementing AgentBehavior — performs snapshot → Brain::think → produce FileChanges lifecycle.
- **apps/coordinator**: Rewritten with clap CLI args (--task, --kind, --workers), wiring of all infrastructure components (MockBrain, MockRepository, MockValidationPipeline, MockWorkflowDriver), AppBehaviorFactory that creates MockWorkerAgent for each task.
- **apps/cli**: CLI stub binary.
- **Crate structure**: All 7 crate Cargo.toml files with proper dependency declarations.
