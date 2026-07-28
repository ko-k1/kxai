---
title: Architecture
tags: [core, system-structure, daemon, client]
related: [../vision/vision.md, ../core/event-system.md, project-structure.md, ../agents/conversational-agent.md]
glossary: [Daemon, DaemonClient, Event Bus, Runtime, Scheduler, Repository, SamplingBackend]
priority: required
reading_order: 2
---

# Architecture

Status: **Current** as of 2026-07-26.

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
part of normal daemon startup, not an optional plugin. CLI commands use
`DaemonGateway` for connected operations or `LocalGateway` over the same
application services for self-contained tasks/chat. The TUI uses daemon
task/status APIs and can use daemon-backed chat child tasks when both sides
refer to the same canonical project root.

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

The TUI treats domain, effects, persistence, and rendering as separate state
boundaries. Pure `Action -> reducer -> Effect` handling does not require a
terminal or daemon. App-owned services perform daemon, session, compaction,
configuration, and shell I/O. `RenderState` owns frame-derived transcript
caches, overlay/input geometry, tab/pane hit areas, and animation state;
domain `ChatEntry`, `ToolActionState`, and `ChatWorkspace` do not.

Views receive immutable session catalogs and `ShellRenderSnapshot` values,
never a live `SessionStore` or `ShellSession`. Cross-package chat events use a
256-item channel and provider/client stream deltas use a 64-item channel.
Synchronous provider parsers report saturation, while a closed presentation
receiver does not invalidate the final RPC result. The GUI EventFrame queue is
the explicit Phase 11 exception.

## Daemon transports

The daemon exposes:

- length-prefixed JSON request/response frames over TCP;
- dedicated TCP event-subscription connections;
- daemon-owned, cursor-replayable chat streams over dedicated attachment
  connections;
- loopback HTTP task/status endpoints;
- SSE event streaming and the bundled dashboard.

Streaming provider execution belongs to `ChatService`, not to the TCP
connection that started it. `chat_session.start` returns an opaque session ID,
`chat_session.attach` replays from the caller's next cursor before following
live deltas, and `chat_session.get` exposes retained terminal state.
`chat_session.resolve` maps the TUI's persisted conversation UUID to its newest
provider stream, allowing another TUI instance opening that conversation to
replay and follow the live response automatically. Multiple clients may attach
independently; disconnecting one attachment does not cancel the provider run or
affect other clients. Completed and failed sessions remain available for 15
minutes after their most recent access.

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

## Typed client and endpoint discovery

`kxai-client` is a typed adapter over `kxai-protocol`, not a general framing
library. `DaemonClient` retains the complete `DaemonEndpoint` that completed
its status handshake. Request, chat, and subscription sockets all use that
same host and port, so an explicit or discovered non-default host is not
silently replaced with loopback.

The single-flight request model rejects mismatched response IDs, wrong frame
shapes, unsupported response protocol versions, missing or invalid typed
results, and disconnect before a response. Streaming chat similarly rejects a
delta for another request, while subscription frames validate their
subscription ID. The client-local transport module has been removed; both
client and server use the bounded codec owned by `kxai-protocol`.

Discovery evaluates project endpoint records from the starting directory
through each parent (nearest first), then the platform user-wide endpoint, then
`127.0.0.1:42137`. Malformed or unreadable records are retained as diagnostics
instead of hiding lower-precedence candidates. Current endpoint records store
the bound host/port plus schema, protocol, process, opaque instance, startup,
and project diagnostics. Writes atomically replace the record; legacy
port-oriented JSON remains readable as loopback schema 0 during the migration
window.

## CLI application adapters

`kxai` is a library-backed terminal adapter. Its binary owns only parsing,
logging, top-level error display, and process exit. Command handlers depend on
task, chat, status, agent, and event gateway traits; the production adapters
are the typed daemon client and `DaemonApplication`.

Self-contained and connected task creation share argument mapping, the
subscribe-before-submit sequence, task-ID event filtering, waiting, timeout
handling, and rendering. Local runtime ownership is explicit and shutdown is
attempted on success and error. Chat backend/tool resolution and self-contained
bootstrap also cross the application boundary rather than reconstructing
provider/repository state in the command.

The terminal contract has deterministic text tables and structured JSON.
Non-streaming JSON output is one document; trace/log output is NDJSON.
Categorized exit statuses distinguish internal, invalid-input, unavailable,
unsupported, and operation-failed cases. Daemon `ProtocolErrorCode` values are
retained by the typed client and mapped at the CLI adapter boundary.

`EventStream::checkpoint()` records the next undelivered journal cursor for an
ordinary disconnect. `EventStream::reconnect()` reuses the stream's endpoint,
and `DaemonClient::resume_events(...)` resumes a saved checkpoint on the
active client's endpoint. A terminal `EventGap` instead requires refreshing
consumer snapshots and then resuming from `gap.next_cursor`; the
`SubscriptionCheckpoint::after_resync(...)` constructor makes that distinction
explicit.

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
inside `kxai-agents`. Phase 10 checks additionally keep filesystem I/O and
session/shell runtime types out of TUI model/update/view code, frame geometry
and caches out of domain models, removed prototypes absent, and chat/event
channels bounded outside the deferred GUI path.

Protocol DTOs are exposed through focused `kxai-protocol` modules. For one
migration release their definitions remain compatibility-backed by matching
focused `kxai_shared::protocol` modules, avoiding duplicated Rust types and a
crate cycle. Core owns a separate provider-neutral conversation model;
`kxai-application::protocol_conversion` performs explicit conversion at daemon
and client adapter boundaries.

`crates/semantic` is a non-publishable experimental workspace member. Its
parsing, query, impact, and cache APIs return explicit `NotImplemented` errors,
and dependency checks keep it disconnected from production.

## Consumer status

| Consumer | Current role |
|---|---|
| `kxai` CLI | Tested gateway-backed task/agent/status/config/trace operations, text/JSON contracts, shared self-contained/connected task execution, self-contained chat |
| `kxai-tui` | Reducer/effect task dashboard with grouped state, bounded daemon/shell services, event/node views, profile chat, versioned recoverable sessions/compaction, confirmations, embedded shell |
| `kxai-gui` | GPUI task client with a pure tested reducer, active-endpoint gateway, bounded event memory, and no conversational-agent integration |

The GUI implementation is Windows-focused in current development. Its pure
model/gateway behavior is tested, but it is not documented as a completed
portable client until broader platform UI builds exist.

## Durability and isolation limits

- Runtime task/agent state and the event journal are in memory.
- Content/tree objects and commit JSONL are filesystem-persistent, but
  repository snapshot handles are not fully reconstructed after restart.
- Filesystem commit/rollback restores ordinary mid-operation failures; crash
  residue is reported, not automatically replayed.
- There is no built-in worktree, container, microVM, syscall, or network
  sandbox.
- TUI chat/session storage is a separate versioned persistence subsystem and
  is not part of repository transactions. Its own append/compaction
  transactions replay committed partial writes and clean uncommitted stages
  at startup.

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
- [Phase 8 typed client migration](../migrations/phase-8-typed-client-discovery.md)
- [Phase 9 CLI adapter migration](../migrations/phase-9-cli-adapters.md)
- [Phase 10 TUI migration](../migrations/phase-10-tui-state-persistence.md)
- [Package refactoring plan](../../plans/package-by-package-refactoring-plan.md)
