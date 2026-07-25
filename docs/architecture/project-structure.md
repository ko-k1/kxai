---
title: Project Structure
tags: [project, structure, crates, layout, dependencies]
related: [architecture.md, configuration.md, ../migrations/phase-3-package-skeleton.md, ../migrations/phase-4-protocol-decomposition.md, ../migrations/phase-5-infrastructure-adapters.md, ../migrations/phase-6-agent-behaviors.md, ../migrations/phase-7-daemon-application.md]
glossary: [Project Structure, Dependency Direction, SamplingBackend, DaemonClient]
priority: required
reading_order: 3
---

# Project structure

Status: **Current** as of 2026-07-25.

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
│   └── check_dependency_boundaries.py
└── crates/semantic/     experimental crate, not a workspace member
```

## Enforced dependency direction

Reusable crates have these direct workspace dependencies:

```text
shared
├── core
│   ├── agents
│   └── infrastructure
└── protocol
    └── client

shared + core + protocol + client + infrastructure + agents
                              │
                              ▼
                         application
```

More precisely:

| Package | Allowed direct workspace dependencies |
|---|---|
| `kxai-shared` | none |
| `kxai-core` | `kxai-shared` |
| `kxai-protocol` | `kxai-shared` |
| `kxai-client` | `kxai-shared`, `kxai-protocol` |
| `kxai-infrastructure` | `kxai-shared`, `kxai-core` |
| `kxai-agents` | `kxai-shared`, `kxai-core` |
| `kxai-application` | all lower packages required for composition |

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
- TUI model/view code does not import infrastructure.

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

Owns daemon endpoint discovery and typed TCP client operations. Its transport
module wraps the protocol frame codec to preserve existing client imports.
Server code does not depend on those wrappers.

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

- `apps/cli` parses commands, assembles self-contained services when requested,
  and renders terminal output.
- `apps/kxaid` owns thin TCP/HTTP controllers, listener/connection
  supervision, endpoint-file lifetime, and rendering the bundled dashboard.
  Runtime bootstrap and daemon use cases come from `kxai-application`; TCP
  framing comes directly from `kxai-protocol`.
- `apps/tui` separates `app` composition/I/O, `model` state, `update` events,
  and `view` rendering. Repository mention traversal and attachment reads are
  application-side; model/view modules do not import infrastructure.
- `apps/gui` is a client-facing GPUI executable with no agent/provider
  composition.

## Experimental package

`crates/semantic` is present on disk but is not listed in workspace members.
Its parser/index/query behavior is prototype or stub behavior and has no
production integration. Adding it to the workspace is a later quarantine and
test-contract phase, not an implicit current capability.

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
application/agent and application/transport boundaries.
