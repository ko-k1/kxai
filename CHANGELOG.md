# Changelog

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
