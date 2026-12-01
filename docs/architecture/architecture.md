---
title: Architecture
tags: [core, system-structure, daemon, client]
related: [../vision/vision.md, ../core/event-system.md, project-structure.md, ../agents/conversational-agent.md, ../semantic/overview.md, ../adr/0010-semantic-world-direction.md]
glossary: [Daemon, DaemonClient, Event Bus, Runtime, Scheduler, Repository, SamplingBackend]
priority: required
reading_order: 2
---

# Architecture

Status: **Current — runtime, with the Future semantic direction mapped onto it** as of
2026-11-24.

## Running forms

koteli has daemon-backed and self-contained execution paths.

```text
                                   ┌─────────────┐
                                   │   kotelid     │
                                   │ runtime +   │
                                   │ repository  │
                                   └──────┬──────┘
                       TCP JSON frames    │    loopback HTTP/REST/SSE
                     ┌────────────────────┼────────────────────┐
                     ▼                    ▼                    ▼
                  koteli-cli             koteli             koteli-gui

                  koteli-cli chat ── in-process runtime/repository/provider
```

`kotelid` starts the TCP listener and the loopback HTTP server (HTTP is normal
startup, not a plugin), and, when the user's `koteli.toml` sets
`[remote] listen`, a TLS listener for clients on other machines
([remote sessions](../core/security-model.md#remote-sessions-design)). `koteli-cli` commands that need the daemon reach it
through `DaemonGateway`. Four do not: `chat` runs the same application
services in its own process through `LocalGateway`, `start` runs a runtime
with no listener, and `config` and `task cost` (without a task id) read
local files.
Chat turns run in the daemon's agent loop for every client
([ADR-0005](../adr/0005-daemon-owned-agent-loop.md)); a turn that may write and
execute can hand a coding task to the pipeline with `run_coding_task`
([ADR-0006](../adr/0006-chat-delegates-coding-tasks.md)).

## Core principle

> AI is cognition, not infrastructure.

The runtime owns state, scheduling, dependency management, permissions,
persistence, validation, eventing, consistency, and every state change.
Models own interpretation, reasoning, hypotheses, planning, and language. A
model proposes; the runtime validates and commits. Everything below applies
this split, and the [Semantic World](../semantic/overview.md) direction
([ADR-0010](../adr/0010-semantic-world-direction.md)) extends it from files
and tasks to what agents know.

## Layers: today and the semantic direction

```text
            Interaction routing                         Future
                   │
            Semantic World ── world state, entities,    Future
                   │          blocks, evidence, causal history
            Context Compiler ─────────────────────────  Partial: worker code map
                   │
            Agents / models → intent, proposal          Current (code workers, chat turns)
                   │
            Runtime validation → commit                 Current (workflow, capabilities)
                   │
            Observation → event journal, repository     Current (journal, snapshots)
```

| Layer | Status | Today |
|---|---|---|
| [Interaction routing](../semantic/interaction-routing.md) | Future | Chat turns delegate by model choice (`run_coding_task`) |
| [Semantic World](../semantic/semantic-world.md), [world state](../semantic/world-state.md) | Future | Authoritative state exists per subsystem, with no world version |
| [Context Compiler](../semantic/context-compiler.md) | Partial | The [worker code map](../adr/0008-graph-projected-worker-context.md), over the [code graph](../adr/0007-syntactic-code-graph.md) |
| [Cognitive transactions](../semantic/cognitive-transaction.md), [consistency](../core/consistency-model.md) | Future over Current | Original-content hashes checked before commit |
| [Evidence](../semantic/evidence-graph.md) and [verification](../semantic/verification-model.md) | Future over Current | The validation pipeline judges code changes |
| [Causal graph](../semantic/causal-graph.md) | Future | Cursor-ordered event journal with optional parent events |
| [Semantic memory](../semantic/semantic-memory.md) | Future | None |

The rest of this page describes the Current layers.

## Core runtime

`koteli-core` owns deterministic domain behavior: the task state machine and
transition validation; scheduler graph/dependency rules; the single-writer
runtime with a reliable worker-outcome channel; observational `EventBus`
publication and journal; repository, validation, workflow, agent, and
model/tool-loop ports. Task correctness never depends on a broadcast
subscriber receiving a completion event — outcomes arrive over the reliable
channel, each transition applies once, then observation events publish.

Tasks use the ten `TaskState` values (`Pending` … `Merged`), file/symbol/
module/schema context references, read-only/read-write scope, token/duration/
retry/deadline values, and read/write/execute tool permissions. See
[task-system.md](../core/task-system.md).

## Repository and workflow

The `Repository` port and the `WorkspaceRepository` per-worker write overlay
live in `koteli-core`; concrete adapters in `koteli-infrastructure`:
`InMemoryRepository` (volatile), `FilesystemRepository` (content-addressed
blobs/trees in a store the daemon keeps outside the project, failure-atomic
multi-file transactions staged under `.koteli/store/transactions`),
`WorkingTreeRepository` (direct working-tree access with no object store, so
interactive chat never creates a `.koteli` in a directory that has none), plus
`CapabilityEnforcer` for agent-facing path/action checks. Clients name the one
they want by intent (`ChatWorkspaceStore`) rather than supplying an adapter.
Command validation materializes the proposed workspace in a temp directory,
validates there, binds validated hashes to commit bytes, and re-checks
optimistic-hash preflight immediately before mutation; interrupted-transaction
residue is reported on open, never silently discarded. See
[repository-model.md](../core/repository-model.md),
[workflow.md](../core/workflow.md), [security-model.md](../core/security-model.md).

## Agent behavior

`koteli-agents` holds `CodeWorkerAgent` (file-scoped model/tool work),
agent-owned `CodeBehaviorFactory` with immutable validated context,
`CoordinatorAgent` (multi-file decomposition), and repository-port-backed
worker tools. `koteli-application::ApplicationBehaviorFactory` routes behavior;
focused services own profile resolution, backend caching/health, and
capability-scoped repository/tool composition; runtime installation is
one-shot. Agents depend only on core/shared ports — no provider construction,
credential resolution, filesystem repositories, or daemon clients. Tool writes
stay in the workspace overlay until `WorkflowDriver` validates and commits the
`FileChange` values; context and tool results are bounded; coordinators
reconcile children from reliable runtime snapshots, cancel unfinished
siblings on failure, and yield scheduler capacity while waiting so one-worker
runtimes never deadlock.

## Model and chat adapters

`SamplingBackend` implementations live in infrastructure: deterministic
`OfflineBackend` (via the compatible `mock` provider name), Anthropic,
Gemini, and OpenAI-compatible providers including configured compatible
endpoints. Core owns provider-neutral conversation, tool, telemetry, and
chat-loop interfaces; infrastructure owns provider/filesystem/process
adapters; application owns interactive tool composition (local and
daemon-backed child-task tools).

Resource bounds: provider HTTP bodies ≤32 MiB (one SSE event ≤1 MiB);
subprocess stdout/stderr ≤8 MiB each, with overflow/timeout terminating and
reaping the child; provider secrets in a redacted process-local wrapper.
Interactive chat (CLI/TUI) derives TUI tool catalogs from profile permissions
and shares one project-path resolver. Processes run through `bash` and
operator-declared command tools, authorized by the application; only the
optional OCI mode isolates them
([process execution](../core/security-model.md#process-execution)).

TUI state boundaries: pure `Action -> reducer -> Effect` handling needs no
terminal or daemon; app-owned services do daemon/session/compaction/config/
shell I/O; `RenderState` owns frame-derived caches, geometry, hit areas, and
animation — never domain `ChatEntry`, `ToolActionState`, or `ChatWorkspace`.
Views take immutable session catalogs and `ShellRenderSnapshot` values.
Cross-package chat events use a 256-item channel, provider/client stream
deltas a 64-item channel whose async producers await room, and a closed
presentation receiver never invalidates the final RPC result.

## Daemon transports

TCP length-prefixed JSON request/response frames, dedicated TCP
event-subscription connections, daemon-owned cursor-replayable chat streams
over attachment connections, loopback HTTP task/status endpoints, and SSE
streaming plus the bundled dashboard. The opt-in remote listener serves the
same TCP frames over TLS 1.3 to client tokens only
([client tokens](../agents/interaction-model.md#client-tokens)). Streaming execution belongs to
`ChatService`, not the starting connection: `chat_session.start` returns an
opaque ID, `attach` replays from the caller's cursor then follows live
deltas, `get` exposes retained terminal state, and `resolve` maps a TUI
conversation UUID to its newest provider stream so another TUI instance can
replay and follow it. Attachments are independent — disconnecting one never
cancels the run — and completed/failed sessions persist 15 minutes past last
access. A turn's stream is transient; the conversation itself is stored by
`ChatService` on disk per project and outlives the daemon (`conversation.*`,
[ADR-0015](../adr/0015-daemon-owned-conversations.md),
[conversational agent](../agents/conversational-agent.md#current-implementation)).

`koteli-application::daemon::DaemonApplication` is the immutable facade for both
transports (typed task/agent/chat/event/status services). Controllers receive
no runtime maps, locks, event bus, credentials, or behavior factory; the
application layer resolves config and owns runtime/provider/repository
assembly. The TCP controller separates lifecycle, typed dispatch, chat
streaming, subscription forwarding, and response mapping; both sides use the
bounded `koteli-protocol` codec (`kotelid` never imports client framing). RPC
dispatch parses canonical `RpcMethod`, reads legacy envelope v0 and current
v1, rejects other versions, and returns stable error categories with
compatibility text; HTTP handlers call the same services with the same DTOs.

Every event carries a monotonic journal cursor. Subscriptions register for
live notifications before replay, de-duplicate replay/live races, and repair
lag from the bounded journal; an unretained cursor yields an explicit terminal
gap (with last delivered cursor) requiring snapshot resynchronization. A slow
socket blocks only its own forwarding task. `kotelid` joins owned TCP/HTTP/
runtime tasks on shutdown and removes endpoint files only when they still
identify that daemon.

## Typed client and endpoint discovery

`koteli-client` is a typed `koteli-protocol` adapter. `DaemonClient` retains the
complete `DaemonEndpoint` from its status handshake and reuses that host:port
for request, chat, and subscription sockets — a discovered non-default host is
never silently replaced with loopback. Single-flight requests reject ID
mismatches, wrong shapes, unsupported versions, missing/invalid typed
results, and early disconnects; chat deltas and subscription frames are
validated the same way. The bounded protocol codec is shared; the one socket
type, `koteli_client::socket::Transport`, is plain TCP or TLS that accepts
only the certificate a stored remote pins.

Discovery takes the runtime records under `~/.koteli/runtime` whose project
root holds the start directory (nearest first), then project records an older
daemon left from the start directory through parents, then the platform
user-wide endpoint, then `127.0.0.1:42137`
([endpoint discovery](../agents/interaction-model.md#endpoint-discovery));
`--daemon <name>` skips discovery for a stored remote
([remote daemons](../agents/interaction-model.md#remote-daemons)). Malformed records stay as diagnostics without hiding
lower-precedence candidates. Current records carry bound host/port, schema,
protocol, process, instance, startup, and project diagnostics, and legacy port
JSON still decodes as loopback schema 0. `kotelid` is the only writer: it
replaces records atomically and removes them only while they still identify
that daemon, so the client crate reads but never publishes.

## CLI application adapters

The `koteli-cli` binary owns parsing, logging, error display, and exit only;
handlers depend on task/chat/status/agent/event gateway traits backed by the
typed daemon client or, for `chat`, `DaemonApplication`. No command creates a
task ([ADR-0012](../adr/0012-sessions-own-orchestration.md)): `ask` runs one
chat turn in the daemon and reports the tasks it delegated. The commands that
build a runtime (`chat`, `start`) shut it down explicitly on success and
error; chat/tool resolution and bootstrap cross the application boundary
instead of rebuilding provider/repository state.

Terminal contract: deterministic text tables, one-document JSON (NDJSON for
trace/log), categorized exits (internal, invalid-input, unavailable,
unsupported, operation-failed), with daemon `ProtocolErrorCode` values mapped
at the CLI boundary. `EventStream::checkpoint()` records the next undelivered
cursor for ordinary disconnects; `reconnect()` reuses the stream endpoint and
`resume_events(...)` resumes a saved checkpoint on the active endpoint. A
terminal `EventGap` requires snapshot refresh then resume from
`gap.next_cursor` (`SubscriptionCheckpoint::after_resync(...)` encodes the
distinction).

## Current workspace dependency graph

```text
shared
├── core
│   ├── agents
│   └── infrastructure
└── protocol
    └── client

semantic (no workspace deps) ───────────────────────► application only
shared/core/protocol/client/infrastructure/agents ──► application
application/client/concrete adapters ───────────────► executable composition
```

CI derives workspace edges from `cargo metadata`, judging production and
dev-only edges separately; source checks forbid agents→infrastructure,
infrastructure→client/protocol, production daemon→client, executables
implementing system-owned ports, daemon client
framing, infrastructure imports in TUI model/view, non-`koteli-protocol` wire
imports, raw RPC spellings outside `RpcMethod`, provider/credential lookup or
removed Phase 6 symbols in `koteli-agents`, filesystem I/O and session/shell
runtime types in TUI model/update/view, geometry/caches in domain models,
removed prototypes, and unbounded chat/event channels. Protocol DTOs are
defined in focused `koteli-protocol` modules and reuse `koteli-shared` IDs,
events, errors, and context telemetry over the one-way `protocol -> shared`
edge; `koteli-shared` owns no transport types. Core owns the provider-neutral
conversation model with explicit conversion in
`koteli-application::protocol_conversion`. `crates/semantic` is a pure
syntactic code graph whose only consumer is `koteli-application`'s
`code_graph` service; the checker keeps it free of I/O and async runtimes.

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
                   cli / kotelid / tui / gui
```

Executables are composition roots and may reference client/application/
concrete adapters, but presentation models and renderers stay behind local or
application/core interfaces.

## Consumer status

| Consumer | Current role |
|---|---|
| `koteli-cli` | Tested gateway-backed task/agent/status/config/trace/audit ops, text/JSON contracts, one scripted chat turn (`ask`), in-process chat |
| `koteli` | Reducer/effect dashboard, grouped state, bounded daemon/shell services, event/node views, profile chat, versioned recoverable sessions/compaction, confirmations, embedded shell |
| `koteli-gui` | GPUI agent-chat and task client for Windows and Linux (Wayland/X11): threads run daemon agent turns with approvals; pure tested reducer, active-endpoint gateway, bounded event memory |

## Durability and isolation limits

Each limit is owned by the page it links; this list only points there.

- The runtime holds task and agent state in memory. `kotelid` also records
  each task, journals events to files, and checkpoints code workers, so a
  restart keeps history and can resume an interrupted worker; it does not
  rebuild the running state
  ([task records](../core/execution-runtime.md#task-records-and-restart),
  [durable journal](../core/event-system.md#durable-journal)).
- Content/tree objects and commit JSONL persist, but snapshot handles are not
  fully reconstructed after restart
  ([repository model](../core/repository-model.md#implementations)).
- Commit/rollback restores ordinary mid-operation failures, and `kotelid`
  undoes a commit a crash interrupted at its next start; an interrupted
  rollback still stops startup
  ([transactions](../core/repository-model.md#multi-file-transaction-behavior)).
- Isolation is application-level. The one OS boundary is the optional OCI
  container for `bash` and command tools; there is no worktree, microVM,
  syscall, or network sandbox around workers, validation, or the daemon
  ([security model](../core/security-model.md#process-execution)).
- TUI chat/session storage is a separate versioned subsystem outside
  repository transactions; committed partial writes replay, uncommitted
  staging is cleaned at startup
  ([chat compaction](smart-compaction.md#versioned-persistence)).

## Related documents

- [Project structure](project-structure.md)
- [Semantic architecture overview](../semantic/overview.md) (Future direction)
- [ADR-0010: Semantic World as the architectural direction](../adr/0010-semantic-world-direction.md)
- [Event system](../core/event-system.md)
- [Repository model](../core/repository-model.md)
- [Workflow](../core/workflow.md)
- [Conversational agent](../agents/conversational-agent.md)
- [0.1.0 compatibility migration](../migrations/phase-12-compatibility-release.md)
- [Package refactoring plan](../../.agents/plans/package-by-package-refactoring-plan.md)
