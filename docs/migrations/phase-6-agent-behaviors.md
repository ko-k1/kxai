---
title: Phase 6 Agent Behavior Migration
last_updated: 2026-07-25
---

# Phase 6 agent behavior migration

Status: **Current migration contract** as of 2026-07-25.

Phase 6 separates application composition from agent behavior. It is a Rust
API break only: daemon frames, persisted task JSON, tool names, provider
selectors, and repository formats are unchanged.

## Rust API mapping

| Removed API | Replacement |
|---|---|
| `kxai_agents::WorkerAgent` | `kxai_agents::CodeWorkerAgent` |
| `WorkerAgent::new_with_prepared_repository(...)` | `CodeBehaviorFactory::create(CodeWorkerInput)` |
| `kxai_application::AppBehaviorFactory` | `kxai_application::ApplicationBehaviorFactory` |
| `factory.set_runtime(runtime, event_bus)` | `factory.install_runtime(runtime)?` |
| chat backend `(backend, model, prompt, context_window)` tuple | `ResolvedChatBackend` fields |

`CodeWorkerInput` requires the complete task, agent ID, scoped repository,
explicit tool catalog, and `CodeModelContext`. `CodeBehaviorFactory` validates
and assembles the immutable worker context asynchronously. Provider
construction, environment/API-key lookup, backend caching, profile health,
capability adapters, and runtime installation remain in `kxai-application`.

`install_runtime` is one-shot and returns `RuntimeInstallError` if called
again. Replacing a live runtime in one factory is no longer supported because
it could split a coordinator and its children across runtime state.

## Intentional behavior changes

- An unknown named profile returns
  `ProfileResolutionError::UnknownProfile`; it no longer silently uses the
  default backend.
- A code worker rejects empty descriptions, zero token budgets, missing file
  scope, non-file contexts, invalid repository paths, and multiple writable
  targets with `CodeWorkerBuildError`.
- One repository context file is limited to 1 MiB and all eagerly assembled
  repository context is limited to 4 MiB. Oversized input returns a typed
  build error before a provider call.
- A task without read permission receives no repository file content and no
  read/search tools. Snapshot hashes still preserve optimistic conflict
  detection for permitted writes.
- Worker `read_file` and `write_file` payloads are limited to 1 MiB.
  `search_files` renders at most 200 paths; `grep_code` scans at most 100
  bounded files and renders at most 50 bounded lines.
- More than one distinct writable path uses `CoordinatorAgent`. Each child has
  one writable path plus the parent's shared read-only contexts, profile,
  budget, deadline, permissions, and retry feedback.
- Coordinator completion comes from runtime snapshots, not observation
  events. Missing query entries are errors; child failure cancels unfinished
  siblings; shutdown, partial submission, and query failure cancel submitted
  children.
- A coordinator yields scheduler capacity while waiting. Multi-file work
  therefore progresses with a runtime concurrency limit of one without hiding
  the parent from running-task snapshots.
- Runtime child submission requires the task owner to match a running parent
  agent and rejects child dependencies.

## Compatibility notes

There is no deprecated alias for `WorkerAgent` or `AppBehaviorFactory`.
Retaining either name would preserve the misleading general-worker and broad
composition contracts that this phase removes. Consumers must migrate in the
same release.

The repository tools remain named `read_file`, `write_file`, `search_files`,
and `grep_code`, with their existing JSON argument fields. The `mock` provider
selector continues to select `OfflineBackend`.

## Verification

Phase 6 adds direct coverage for:

- validated worker shapes, permission-specific context, resource limits,
  deterministic latency, provider failures, and change extraction;
- profile resolution, backend health isolation, capability/tool propagation,
  factory routing, and one-shot runtime installation;
- multi-file decomposition, dropped-observation independence, child failure,
  partial submission, incomplete/query failure, parent shutdown, and
  single-worker runtime progress;
- source rules preventing provider/environment lookup, removed factory/worker
  symbols, and infrastructure dependencies in `kxai-agents`.

See [Worker Agent](../agents/worker-agent.md) and
[Project Structure](../architecture/project-structure.md) for the current
ownership model.
