---
title: Project Structure
tags: [project, structure, crates, layout, dependencies]
related: [architecture.md, configuration.md, ../migrations/phase-3-package-skeleton.md, ../migrations/phase-4-protocol-decomposition.md, ../migrations/phase-5-infrastructure-adapters.md, ../migrations/phase-6-agent-behaviors.md, ../migrations/phase-7-daemon-application.md, ../migrations/phase-8-typed-client-discovery.md, ../migrations/phase-9-cli-adapters.md, ../migrations/phase-10-tui-state-persistence.md, ../migrations/phase-11-gui-semantic-quarantine.md, ../migrations/phase-12-compatibility-release.md]
glossary: [Project Structure, Dependency Direction, SamplingBackend, DaemonClient]
priority: required
reading_order: 3
---

# Project structure

Status: **Current** as of 2026-07-26.

This page describes the checked-in workspace. Future distributed workers,
storage backends, semantic indexing, and feature flags are not presented as
current structure.

## Workspace packages

```text
kxai/
├── crates/
│   ├── shared/          cross-process/domain value types, IDs, errors, events
│   ├── core/            deterministic runtime domain and ports
│   ├── protocol/        RPC method IDs and neutral frame codec
│   ├── client/          daemon client and endpoint discovery
│   ├── infrastructure/  filesystem, model, process, validation adapters
│   ├── agents/          worker and coordinator behavior
│   └── application/     provider/agent/tool composition
├── apps/
│   ├── cli/             `kxai` terminal commands and self-contained assembly
│   ├── kxaid/           daemon TCP and loopback HTTP servers
│   ├── tui/             ratatui task/chat/session client
│   └── gui/             GPUI task client
├── scripts/
│   ├── check_dependency_boundaries.py
│   └── generate_dependency_graph.py
└── crates/semantic/     quarantined experimental workspace crate
```

## Enforced dependency direction

The authoritative direct workspace dependency table and diagram are generated
from `cargo metadata` in
[Workspace crate dependencies](../generated/crate-dependencies.md). Regenerate
that artifact after manifest changes and verify it is current with:

```text
python scripts/generate_dependency_graph.py --check
```

Executables are composition roots and may depend on application, client, and
concrete adapters. Their model and view modules should still depend on local
state or application/core interfaces rather than constructing adapters.

CI runs `scripts/check_dependency_boundaries.py`. It reads `cargo metadata` and
also checks the symbol-level boundaries that manifests cannot express:

- infrastructure does not import client or protocol;
- agents do not import infrastructure;
- agents do not resolve provider credentials/backends or use removed Phase 6
  factory/worker symbols;
- daemon framing comes from protocol rather than client;
- client wire DTOs come through protocol;
- TUI model/view code does not import infrastructure;
- TUI model/update/view code performs no production filesystem I/O;
- TUI views do not import session persistence or shell runtime types;
- TUI domain models do not own frame caches, geometry, or hover state;
- chat/event channels are bounded;
- GUI model/reducer code is GPUI- and runtime-independent;
- GUI task operations use the active client gateway rather than importing
  `kxai-client` in `app.rs`;
- production packages do not depend on the experimental semantic crate.

## Package responsibilities

### `crates/shared`

Owns values that genuinely cross package or process boundaries:

- strongly typed identifiers;
- task/event/context/capability values;
- shared error categories;
- focused compatibility-backed daemon DTO definition modules for the current
  Rust-path migration release.

It does not own runtime behavior or concrete I/O.

### `crates/core`

Owns deterministic domain behavior and ports:

```text
agent.rs       behavior/lifecycle ports
chat.rs        chat loop contracts
event.rs       observation bus and journal
model/         provider-neutral sampling conversation and context preparation
repository.rs  Repository port and worker overlay
runtime.rs     single-writer runtime and RuntimeHandle
scheduler.rs   ready-queue and dependency scheduling
task.rs        state transitions and dependency graph
tool*.rs       tool contracts and deterministic tool loop
validation.rs  validation port and result semantics
workflow.rs    validation/commit workflow port
```

Core has no provider, filesystem, client, protocol, daemon, or executable
dependency. Its `model::Message` is also exported as `tool::ChatMessage`; there
is no second transport-owned conversation model inside core.

### `crates/protocol`

Owns transport-neutral daemon protocol mechanics:

```text
error.rs   frame/JSON/I/O error categories
frame.rs   bounded four-byte-length-prefixed JSON codec
method.rs  typed RpcMethod and stable wire spellings
chat/envelope/profile/provider/status/subscription/task.rs
            canonical focused DTO facades
```

Transport consumers import DTOs from `kxai-protocol`. For one migration
release, their focused definitions are compatibility-backed by matching
modules under `kxai_shared::protocol`; this avoids duplicate types and a crate
cycle. Source checks reject the old path in production consumers.

### `crates/client`

Owns daemon endpoint discovery and typed TCP client operations:

```text
client.rs        typed RPC/chat/subscription entry points
connection.rs    private strict request/response framing checks
discovery.rs     project/user/default candidates and endpoint-file lifetime
subscription.rs  cursor checkpoints, reconnect, gap handling, and close
error.rs         transport, discovery, and protocol-violation errors
```

The client retains a complete `DaemonEndpoint`; all additional sockets reuse
its host and port. Framing remains owned by `kxai-protocol`, so there is no
public or private client `transport.rs` compatibility layer and server code
never depends on client mechanics.

### `crates/infrastructure`

Implements core ports using concrete resources:

```text
model/         sampling/chat adapters, provider construction, bounded HTTP
repository/    in-memory/filesystem adapters and content-addressed stores
tools/         project-scoped file, search, and structured-process adapters
process.rs     command policy and execution
project_path.rs canonical project path resolver
validation.rs  materialized-workspace Cargo validation
workflow.rs    transactional validation/commit adapter
test_support/  cfg(test)-only fakes and fault fixtures
```

Provider-neutral model types and repository/validation/workflow ports are
owned by core. Infrastructure exposes concrete adapters; provider wire DTOs
and credentials remain private to `model`.

### `crates/agents`

Owns behavior, not composition:

```text
coordinator.rs       multi-file child-task coordination
repository_tools.rs  repository-port-backed worker tools
worker/              validated context, factory, clock, prompt, observation,
                     and deterministic change extraction
```

The crate accepts core ports and does not resolve provider environment
variables, instantiate filesystem repositories, or create daemon clients.

### `crates/application`

Owns cross-layer composition:

```text
agent/
  profile_resolver.rs named-profile selection and typed unknown-profile errors
  backend_registry.rs provider construction, cache, and profile health
  repository_scope.rs workspace capabilities and explicit tool catalog
  factory.rs          ApplicationBehaviorFactory behavior routing
chat_tools/          local and daemon-backed interactive tool catalogs
daemon/
  application.rs     immutable task/agent/chat/event/status facade
  config.rs          file/override resolution and startup validation
  bootstrap.rs       runtime/provider/repository ownership
  events.rs          cursor replay, lag recovery, and terminal gaps
  tasks.rs           typed task use cases and validation
  agents.rs          typed running-agent use cases
  chat.rs            provider-neutral chat use cases
protocol_conversion.rs explicit wire/core chat conversion boundary
```

`ApplicationBehaviorFactory` owns routing and one-shot runtime installation.
It delegates code-worker construction to the agent-owned
`CodeBehaviorFactory`; provider lookup and concrete repository/capability
composition remain application concerns.

`DaemonApplication` exposes transport-independent services rather than
runtime locks or mutable maps. `DaemonRuntime` owns the runtime task and
provides explicit shutdown/join behavior with abort-on-drop as a final
fallback.

## Executable boundaries

- `apps/cli` is a library-backed terminal adapter. `main.rs` owns process
  concerns; `gateway.rs` adapts typed daemon and local application services;
  command modules orchestrate use cases; `output/format.rs` owns deterministic
  text/JSON contracts. Self-contained composition delegates to
  application-owned config/bootstrap.
- `apps/kxaid` owns thin TCP/HTTP controllers, listener/connection
  supervision, endpoint-file lifetime, and rendering the bundled dashboard.
  Runtime bootstrap and daemon use cases come from `kxai-application`; TCP
  framing comes directly from `kxai-protocol`.
- `apps/tui` separates `app` composition/I/O, `model` state, `update`
  actions/reducer/effects, `session` persistence, owned `daemon`/`shell`
  services, and `view` rendering. `RenderState` owns transcript caches and
  frame geometry; views consume immutable session catalogs and shell
  snapshots. Repository mention traversal, attachment reads, configuration,
  and session mutation are application-side.
- `apps/gui` is a client-facing GPUI executable with a pure model/reducer,
  active-client daemon gateway, and no agent/provider composition.

## Experimental package

`crates/semantic` is a non-publishable workspace member so its contracts are
compiled and tested. Parser/index/query/cache operations return explicit
`NotImplemented` errors. The dependency checker prevents production packages
from consuming it; workspace membership is not an implicit capability claim.

## Verification

The package skeleton is checked with:

```text
python scripts/check_dependency_boundaries.py
cargo check --workspace --all-targets
```

See the [Phase 3 migration guide](../migrations/phase-3-package-skeleton.md) and
[Phase 4 protocol guide](../migrations/phase-4-protocol-decomposition.md) for
package and protocol changes. See the
[Phase 5 infrastructure guide](../migrations/phase-5-infrastructure-adapters.md)
for adapter paths, production type renames, and resource limits. See the
[Phase 6 behavior guide](../migrations/phase-6-agent-behaviors.md) and
[Phase 7 daemon guide](../migrations/phase-7-daemon-application.md) for the
application/agent and application/transport boundaries. See the
[Phase 8 typed client guide](../migrations/phase-8-typed-client-discovery.md)
for endpoint, discovery, strict framing, and subscription recovery changes.
See the [Phase 9 CLI adapter guide](../migrations/phase-9-cli-adapters.md) for
gateway, bootstrap, output, exit-status, and command compatibility changes.
See the
[Phase 10 TUI guide](../migrations/phase-10-tui-state-persistence.md) for
state/effect ownership, bounded chat delivery, render snapshots, and session
format/recovery changes. See the
[Phase 11 GUI and semantic guide](../migrations/phase-11-gui-semantic-quarantine.md)
for pure GUI behavior, active-client ownership, bounded event state, and the
experimental semantic quarantine.
The [Phase 12 compatibility guide](../migrations/phase-12-compatibility-release.md)
consolidates all supported Rust, wire, endpoint, configuration, and persisted
session migrations for the 0.1.0 release candidate.
