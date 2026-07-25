---
title: Architecture
tags: [core, system-structure, daemon, client]
related: [../vision/vision.md, ../core/event-system.md, project-structure.md, ../agents/conversational-agent.md]
glossary: [Daemon, DaemonClient, Event Bus, Runtime, Scheduler, Repository, SamplingBackend]
priority: required
reading_order: 2
---

# Architecture

Status: **Current** as of 2026-07-25.

## Running forms

kxai has both daemon-backed and self-contained execution paths.

```text
                                  ┌─────────────┐
                                  │   kxaid     │
                                  │ runtime +   │
                                  │ repository  │
                                  └──────┬──────┘
                      TCP JSON frames    │    loopback HTTP/REST/SSE
                    ┌────────────────────┼────────────────────┐
                    ▼                    ▼                    ▼
                 kxai CLI             kxai-tui             kxai-gui

                 kxai CLI ── self-contained runtime/repository/provider
```

`kxaid` starts the TCP listener and the loopback HTTP server. HTTP is currently
part of normal daemon startup, not an optional plugin. CLI commands can connect
to the daemon or assemble a local runtime; CLI chat is self-contained. The TUI
uses daemon task/status APIs and can use daemon-backed chat child tasks when
both sides refer to the same canonical project root.

## Core runtime

`kxai-core` owns deterministic domain behavior:

- the task state machine and transition validation;
- scheduler graph/dependency rules;
- the single-writer runtime and reliable worker-outcome channel;
- observational `EventBus` publication and journal;
- repository, validation, workflow, agent, model/tool-loop ports.

Task correctness no longer depends on a Tokio broadcast subscriber receiving a
completion event. The runtime receives worker outcomes through a reliable
internal channel, applies each transition once, then publishes observation
events.

Tasks currently use:

- `Pending`, `Queued`, `Running`, `Passed`, `Failed`, `Retry`,
  `RetryExhausted`, `Suspended`, `Cancelled`, and `Merged` states;
- file/symbol/module/schema context references;
- read-only/read-write scope;
- token, duration, retry, and deadline values;
- read/write/execute tool permissions.

See [task-system.md](../core/task-system.md) for the transition contract.

## Repository and workflow

The `Repository` port is in `kxai-core`; adapters are in
`kxai-infrastructure`.

- `WorkspaceRepository` is the private per-worker write overlay.
- `InMemoryRepository` is the volatile in-memory adapter.
- `FilesystemRepository` uses verified content-addressed blobs/trees and
  failure-atomic multi-file transactions under `.kxai/store`.
- `CapabilityEnforcer` applies agent-facing path/action checks.

The command validation adapter materializes the proposed workspace into a
temporary directory, validates there, binds validated proposed-file hashes to
commit bytes, and relies on repository optimistic hash preflight immediately
before mutation. Interrupted transaction residue is reported on repository
open rather than silently discarded.

See [repository-model.md](../core/repository-model.md),
[workflow.md](../core/workflow.md), and
[security-model.md](../core/security-model.md).

## Agent behavior

`kxai-agents` currently contains:

- `CodeWorkerAgent` for file-scoped model/tool work;
- agent-owned `CodeBehaviorFactory` and immutable validated worker context;
- `CoordinatorAgent` for multi-file decomposition;
- repository-port-backed worker tools.

`kxai-application::ApplicationBehaviorFactory` routes behavior while focused
application services own profile resolution, backend caching/health, and
capability-scoped repository/tool composition. Runtime installation is
one-shot. Agents depend only on core/shared ports; they do not construct
providers, resolve credentials, instantiate filesystem repositories, or create
daemon clients.

Workers receive repository-backed tools. Tool writes remain in the workspace
overlay until `WorkflowDriver` validates and commits their generated
`FileChange` values. Worker context and tool results are bounded. Multi-file
coordinators reconcile child state from reliable runtime snapshots, cancel
unfinished siblings on failure, and yield scheduler capacity while waiting so
one-worker runtimes do not deadlock.

## Model and chat adapters

`SamplingBackend` implementations live in infrastructure:

- deterministic `OfflineBackend` selected by the compatible `mock` provider
  name;
- Anthropic;
- Gemini;
- OpenAI-compatible providers, including configured compatible endpoints.

Core owns the provider-neutral conversation, tool, telemetry, and chat-loop
interfaces. Infrastructure owns provider and filesystem/process adapters.
Application owns interactive tool composition, including local and
daemon-backed child-task tools.

Provider HTTP handling retains at most 32 MiB for one non-streaming body or
one accumulated streaming response, and one SSE event is capped at 1 MiB.
Process adapters capture at most 8 MiB independently for stdout and stderr;
overflow and timeout terminate and reap the child. Provider secrets use a
redacted process-local wrapper.

Interactive chat is implemented by CLI and TUI. TUI tool catalogs are derived
from profile permissions, and all interactive paths share the project-path
resolver. Process tools accept structured program/argument values and are
application-authorized but not OS-sandboxed.

## Daemon transports

The daemon exposes:

- length-prefixed JSON request/response frames over TCP;
- dedicated TCP event-subscription connections;
- loopback HTTP task/status endpoints;
- SSE event streaming and the bundled dashboard.

`kxai-application::daemon::DaemonApplication` is the immutable facade shared
by both transports. It owns typed task, agent, chat, event, and status services;
controllers receive no runtime maps, scheduler locks, event bus, provider
credentials, or behavior factory. The application layer also resolves daemon
configuration and owns runtime/provider/repository assembly.

The TCP controller separates connection lifecycle, typed dispatch, chat
streaming, subscription forwarding, and response mapping. Both server and
client use the bounded codec from `kxai-protocol`; `kxaid` does not import
client framing. RPC dispatch parses the canonical `RpcMethod`, accepts legacy
envelope version `0` and current version `1`, rejects unsupported versions, and
returns stable error categories alongside compatibility text. HTTP task and
status handlers return the same protocol DTOs and call the same services.

Each event has a monotonic journal cursor. A subscription registers for live
notifications before replay, de-duplicates replay/live races, and repairs
broadcast lag from the bounded retained journal. If the requested cursor is no
longer retained, TCP and SSE emit an explicit terminal gap with the last
delivered cursor and require a task/status snapshot resynchronization. A slow
socket can block only its connection-owned forwarding task, not the runtime or
other subscribers.

`kxaid` owns TCP connections and HTTP serving tasks, signals HTTP/SSE
shutdown, aborts and joins connection tasks, and explicitly shuts down and
joins the runtime. Project and user endpoint files are removed only if they
still identify that daemon.

## Current workspace dependency graph

The reusable-crate graph now follows the Phase 3 skeleton:

```text
shared
├── core
│   ├── agents
│   └── infrastructure
└── protocol
    └── client

shared/core/protocol/client/infrastructure/agents ──► application
application/client/concrete adapters ───────────────► executable composition
```

CI derives direct workspace edges from `cargo metadata`. Narrow source checks
also prevent agents-to-infrastructure imports, infrastructure-to-client or
protocol imports, client framing in the daemon, and infrastructure imports in
TUI model/view modules. They also require production wire imports to use
`kxai-protocol`, keep raw RPC method spellings in `RpcMethod`, and prevent
provider credential/backend lookup or removed Phase 6 factory/worker symbols
inside `kxai-agents`.

Protocol DTOs are exposed through focused `kxai-protocol` modules. For one
migration release their definitions remain compatibility-backed by matching
focused `kxai_shared::protocol` modules, avoiding duplicated Rust types and a
crate cycle. Core owns a separate provider-neutral conversation model;
`kxai-application::protocol_conversion` performs explicit conversion at daemon
and client adapter boundaries.

`crates/semantic` exists but is not a workspace member. Its parsing, query, and
cache behavior is prototype/stub behavior and has no production integration.

## Consumer status

| Consumer | Current role |
|---|---|
| `kxai` CLI | Task commands, status/config/trace operations, self-contained and connected execution, self-contained chat |
| `kxai-tui` | Daemon task dashboard, event/node views, profile-based chat, sessions/compaction, confirmations, embedded shell |
| `kxai-gui` | GPUI task client with no conversational-agent integration; currently has no unit-test suite |

The GUI implementation is Windows-focused in current development. It should
not be documented as a completed portable client until platform builds and
pure model/gateway tests exist.

## Durability and isolation limits

- Runtime task/agent state and the event journal are in memory.
- Content/tree objects and commit JSONL are filesystem-persistent, but
  repository snapshot handles are not fully reconstructed after restart.
- Filesystem commit/rollback restores ordinary mid-operation failures; crash
  residue is reported, not automatically replayed.
- There is no built-in worktree, container, microVM, syscall, or network
  sandbox.
- TUI chat/session storage is a separate persistence subsystem and is not part
  of repository transactions.

## Enforced package skeleton

```text
shared ───────────────┬─────────────────────────┐
                     ▼                         ▼
                   core                    protocol
               ┌─────┼─────┐                  │
               ▼     ▼     ▼                  ▼
            agents infrastructure          client
               └────────────┬─────────────────┘
                            ▼
                       application
                            ▼
                  cli / kxaid / tui / gui
```

This is the current reusable-package direction. Executables are composition
roots and may reference client/application/concrete adapters, but presentation
models and renderers should stay behind local or application/core interfaces.

## Related documents

- [Project structure](project-structure.md)
- [Event system](../core/event-system.md)
- [Repository model](../core/repository-model.md)
- [Workflow](../core/workflow.md)
- [Conversational agent](../agents/conversational-agent.md)
- [Package refactoring plan](../../plans/package-by-package-refactoring-plan.md)
