---
title: Phase 3 Package Skeleton Migration
tags: [migration, architecture, protocol, application, dependencies]
related: [../architecture/architecture.md, ../architecture/project-structure.md, phase-2-workspace-security.md, phase-4-protocol-decomposition.md, phase-5-infrastructure-adapters.md]
priority: required
---

# Phase 3 package skeleton migration

> Historical transition note: this guide records the Phase 3 paths. Agent
> factory/worker APIs in its table were subsequently replaced by Phase 6; use
> [Phase 6 agent behavior migration](phase-6-agent-behaviors.md) for current
> agent construction.

Status: **Current** as of 2026-07-25.

Phase 3 changes Rust ownership and import paths without adding product
capabilities. The daemon wire spellings and length-prefixed JSON representation
remain compatible.

## New workspace crates

### `kxai-protocol`

`kxai-protocol` is the neutral boundary shared by the daemon and client. It
owns:

- the bounded length-prefixed JSON frame codec;
- `ProtocolError`;
- the typed `RpcMethod` identifier and its canonical wire spellings;
- compatibility re-exports of the existing protocol DTOs.

Daemon code must import framing from `kxai_protocol::frame`. Client framing
helpers remain temporarily available from `kxai_client::transport`, but they
delegate to the protocol codec.

Phase 4 subsequently split the DTO surface into focused canonical protocol
modules, retained a compatibility-backed shared definition bridge for one
migration release, and separated the core conversation model. See the
[Phase 4 protocol guide](phase-4-protocol-decomposition.md).

Phase 5 then removed the temporary `llm` compatibility surface. Core model
ports use `kxai_core::model`; concrete adapters use
`kxai_infrastructure::model`. See the
[Phase 5 infrastructure guide](phase-5-infrastructure-adapters.md).

### `kxai-application`

`kxai-application` owns composition that needs to coordinate lower layers:

- `AppBehaviorFactory`;
- provider/profile resolution and backend caching;
- interactive tool-catalog composition;
- in-process and daemon-backed child-task tools.

Executables may construct concrete infrastructure and client adapters, but
reusable agent behavior no longer does so.

## Rust path changes

| Before | After | Compatibility |
|---|---|---|
| `kxai_agents::AppBehaviorFactory` | `kxai_application::AppBehaviorFactory` | old path removed |
| `kxai_infrastructure::llm::SamplingBackend` | `kxai_core::model::SamplingBackend` | temporary re-export removed in Phase 5 |
| `kxai_infrastructure::llm::{Conversation, Message, MessageRole, Response}` | `kxai_core::model::{Conversation, Message, MessageRole, Response}` | temporary re-exports removed in Phase 5 |
| `kxai_infrastructure::llm::context::*` | `kxai_core::model::context::*` | temporary re-export removed in Phase 5 |
| infrastructure chat-tool composition | `kxai_application::chat_tools` | old composition exports removed |
| `kxai_infrastructure::thinking::*` | executable-local CLI/TUI presentation state | no public replacement |
| `kxai_agents::MockWorkerAgent` | `kxai_agents::WorkerAgent` | stale alias removed |

`WorkerAgent::new_with_prepared_repository` is public so the application layer
can provide an already overlaid and capability-wrapped repository. Callers of
that constructor are responsible for preserving both boundaries.

## Dependency rules

CI runs `scripts/check_dependency_boundaries.py`, which reads
`cargo metadata --no-deps` and enforces these reusable-crate edges:

```text
kxai-shared       -> no workspace crate
kxai-core         -> kxai-shared
kxai-protocol     -> kxai-shared
kxai-client       -> kxai-shared, kxai-protocol
kxai-infrastructure -> kxai-shared, kxai-core
kxai-agents       -> kxai-shared, kxai-core
kxai-application  -> all lower-layer crates needed for composition
```

The same check guards symbol-level boundaries that metadata cannot express:

- agents may not import infrastructure;
- infrastructure may not import client or protocol;
- client protocol DTOs come through `kxai-protocol`;
- `kxaid` may not import client framing;
- TUI model and view modules may not import infrastructure.

## Compatibility notes

- `RpcMethod::as_str()` preserves every existing method spelling.
- Frame encoding remains a four-byte little-endian length followed by JSON.
- Clean EOF before a frame still returns no frame.
- A partial length prefix is now rejected as malformed I/O instead of being
  mistaken for clean EOF.
- No provider request/response JSON was moved into core; provider-specific DTOs
  remain private to infrastructure adapters.
- This package move did not by itself close the compatibility gate. The Phase
  0 fixtures and baseline/current comparison were completed at the final gate;
  see the
  [Phase 0/12 evidence](../quality/phase-12-performance-baseline.md).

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
