# Changelog

## [0.1.0] — 2026-05-11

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
- **core/runtime**: Coordinator runtime wiring event bus + scheduler + agent lifecycle, command channel for task submission, shutdown handling.
- **infrastructure/llm**: Brain trait (async think method), MockBrain implementation.
- **infrastructure/repository**: Repository trait (read/write/snapshot/propose/commit/rollback), MockRepository implementation.
- **apps/coordinator**: Main binary with tracing initialization, event bus + scheduler + runtime setup, ctrl-c shutdown.
- **apps/cli**: CLI stub binary.
- **Crate structure**: All 7 crate Cargo.toml files with proper dependency declarations.
