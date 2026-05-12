# Changelog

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
