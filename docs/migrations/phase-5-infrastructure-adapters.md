---
title: Phase 5 Infrastructure Adapter Migration
tags: [migration, infrastructure, repository, model, process, validation]
related: [../architecture/architecture.md, ../architecture/project-structure.md, phase-4-protocol-decomposition.md]
priority: required
---

# Phase 5 infrastructure adapter migration

Status: **Current** as of 2026-07-25.

Phase 5 reorganizes concrete adapters by responsibility, removes misleading
production `Mock*` names, and makes resource/failure behavior explicit. It
does not add a provider, tool, validation check, repository operation, or
other product capability.

## Canonical adapter layout

`kxai-infrastructure` now exposes these cohesive surfaces:

```text
model/       sampling/chat adapters, provider construction, HTTP execution
repository/  in-memory/filesystem adapters and content-addressed stores
tools/       project-scoped file, search, and process tools
process.rs   command authorization, timeout, and bounded capture
validation.rs
             baseline and materialized-workspace validation adapters
workflow.rs  transactional validation/commit adapter
test_support/
             cfg(test)-only fakes and fault-injection fixtures
```

Core ports remain owned by `kxai-core`. Provider request/response structs and
secret wrappers are private implementation details of `model`; consumers
construct a configured backend through `model::provider` and receive the core
`SamplingBackend` port.

## Rust path changes

The historical modules are removed rather than retained as duplicate public
paths. Update imports as follows:

| Removed path | Current path |
|---|---|
| `kxai_infrastructure::llm::*` | `kxai_infrastructure::model::*` |
| `kxai_infrastructure::llm::provider` | `kxai_infrastructure::model::provider` |
| `kxai_infrastructure::llm::context::*` | `kxai_core::model::context::*` |
| `kxai_infrastructure::chat::SamplingChatBackend` | `kxai_infrastructure::model::SamplingChatBackend` |
| `kxai_infrastructure::chat_tools::*` | `kxai_infrastructure::tools::*` |
| `kxai_infrastructure::fs_repo::FilesystemRepository` | `kxai_infrastructure::repository::FilesystemRepository` |
| `kxai_infrastructure::capability::CapabilityEnforcer` | `kxai_infrastructure::repository::CapabilityEnforcer` |
| `kxai_infrastructure::sandbox::{ContentStore, TreeStore, SnapshotStore, ...}` | `kxai_infrastructure::repository::store::{ContentStore, TreeStore, SnapshotStore, ...}` |
| `kxai_infrastructure::sandbox::SandboxConfig` | `kxai_infrastructure::repository::RepositoryStoreConfig` |

Direct construction of provider-specific backends/config DTOs is no longer a
public API. Use `model::provider::create_backend`; this keeps provider wire
representations and redacted credentials inside the adapter boundary.

The serialized configuration section remains `[sandbox]` for compatibility.
Only its Rust value type was renamed to describe what it configures.

## Behavior-based production names

| Removed production name | Current name |
|---|---|
| `MockRepository` | `InMemoryRepository` |
| `MockValidationPipeline` | `BaselineValidationPipeline` |
| `MockWorkflowDriver` | `TransactionalWorkflowDriver` |
| `MockBackend` | `OfflineBackend` |

The provider selector string `"mock"` remains accepted for CLI/config
compatibility; it selects the deterministic `OfflineBackend`. Test fakes,
including HTTP `MockResponse`, live only below the crate's `cfg(test)`-gated
`test_support` module. The dependency checker rejects new production type
declarations whose name starts with `Mock`.

## Honest validation results

`BaselineValidationPipeline` is used when no materialized checkout is
available. It still binds the exact expected proposed-file hashes, but
external checks now return `ValidationStatus::Skipped` with a reason instead
of falsely reporting `Passed`.

`CommandValidationPipeline` continues to distinguish required and optional
unavailable checks: an unavailable required check fails, while an unavailable
optional check is skipped.

## Resource and failure limits

The adapter boundary now applies these independent limits:

| Resource | Limit | Failure behavior |
|---|---:|---|
| subprocess stdout capture | 8 MiB | child is terminated; `OutputLimitExceeded` |
| subprocess stderr capture | 8 MiB | child is terminated; `OutputLimitExceeded` |
| non-streaming provider body | 32 MiB | typed invalid-response error |
| accumulated streaming response | 32 MiB | stream attempt fails |
| one server-sent event | 1 MiB | typed invalid-response error |

Process timeout and output-overflow paths terminate and reap the owned child.
Validation commands use the same bounded capture path as interactive process
adapters. HTTP body timeouts measure idle time between chunks, and retry sleep
is bounded independently from request attempts.

Provider usage metadata is normalized in one adapter helper. Backend API keys
use a process-local `SecretString` whose `Debug` and `Display` output is always
`[REDACTED]`; `AgentProfile` also implements redacted `Debug`.

## Fault coverage

Phase 5 retains or adds direct coverage for:

- corrupt content/tree IDs and bytes;
- interrupted and partially installed repository transactions;
- rollback preflight atomicity;
- provider status/body/stream error variants and retry metadata;
- HTTP and accumulated-stream size budgets;
- process output overflow, timeout, and future cancellation;
- exact validation hash binding and skipped baseline checks;
- secret formatting and normalized usage status.

The broader Phase 0 baseline/current comparison is now recorded in the
[Phase 0/12 evidence](../quality/phase-12-performance-baseline.md). Repository
snapshot/commit/rollback changes remain below the 10% investigation threshold.

## Verification

Run:

```text
python scripts/check_dependency_boundaries.py
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check -p kxai-gui
```

On the current Windows toolchain, the dependency/source rules, formatting,
workspace all-target check, strict Clippy, 452 workspace tests, 113 focused
infrastructure tests, GUI check, and diff hygiene pass. Cargo emits only the
upstream `proc-macro-error2 v2.0.1` future-incompatibility notice.
