---
title: Phase 4 Protocol Decomposition Migration
tags: [migration, protocol, compatibility, privacy, chat]
related: [../architecture/architecture.md, ../architecture/project-structure.md, phase-3-package-skeleton.md]
priority: required
---

# Phase 4 protocol decomposition migration

Status: **Current** as of 2026-07-25.

Phase 4 separates daemon wire contracts from the core model without adding a
new RPC or chat capability. JSON compatibility reads are retained, while
secret-bearing public status/profile fields are deliberately removed.

## Canonical ownership

Transport code must import DTOs from `kxai_protocol`. The public facade is
split by responsibility:

```text
chat.rs          chat request/result/stream DTOs
envelope.rs      versioned request and response envelopes
method.rs        RpcMethod and stable method spellings
profile.rs       public agent-profile summaries
provider.rs      public provider readiness
status.rs        daemon discovery and status snapshots
subscription.rs  event subscription DTOs
task.rs          task request/result DTOs
frame.rs         bounded length-prefixed JSON codec
```

For one migration release, the DTO definitions remain physically
compatibility-backed by matching focused modules under
`kxai_shared::protocol`. This avoids either duplicating definitions or creating
a `shared <-> protocol` dependency cycle while existing Rust imports migrate.
No production consumer outside those facade modules imports
`kxai_shared::protocol`; the dependency checker enforces this.

Use these paths:

| Concern | Current path |
|---|---|
| request/response/task/status/profile DTOs | `kxai_protocol::*` |
| core chat messages, tools, failures, streams, request context | `kxai_core::chat` and `kxai_core::tool` |
| provider-neutral sampling conversation | `kxai_core::model` |
| wire/core chat conversion | `kxai_application::protocol_conversion` |

The former core `model::Message` and `tool::ChatMessage` structures are now one
core-owned representation. `kxai_core::tool::ChatMessage` remains a re-exported
name for that type.

## Envelope versions

`RequestEnvelope::new` and all `ResponseEnvelope` constructors emit protocol
version `1`.

- An omitted `protocol_version` decodes as legacy version `0`.
- Daemon request handling accepts versions `0` and `1`.
- Other versions receive `error_code: "invalid_request"` and a clear
  unsupported-version message.
- Current response metadata is optional to legacy Serde shapes, so old clients
  that ignore unknown fields can still decode the response body.

Callers should construct requests with `RequestEnvelope::new` and typed
`RpcMethod` values. Production raw method spellings are rejected by
`scripts/check_dependency_boundaries.py`.

## Stable response error codes

`ResponseEnvelope.error` remains the compatibility human-readable message.
Version `1` may additionally carry:

| `error_code` | Meaning |
|---|---|
| `invalid_request` | malformed envelope, parameter, identifier, or version |
| `method_not_found` | method is unknown to this protocol build |
| `not_found` | requested daemon resource does not exist |
| `conflict` | request conflicts with current state |
| `permission_denied` | policy or capability rejected the request |
| `provider` | structured chat/provider failure |
| `internal` | daemon serialization, state, or controller failure |

Legacy clients may continue using `error`. New clients should branch on
`error_code` when it is present and retain a fallback for version `0`.

## Removed public configuration fields

The following fields no longer exist:

| DTO | Removed fields |
|---|---|
| `ProviderStatus` | `base_url` |
| `DaemonStatusResult` | `llm_api_key`, `llm_base_url`, `llm_temperature` |
| `AgentProfileEntry` | `api_key`, `base_url`, `temperature`, `prompt` |

These values are process-local provider configuration, not public health or
profile state. Preserving them would retain a misleading secret-bearing API,
so this is an intentional breaking Rust API change.

Legacy JSON containing these keys still decodes because unknown fields are
tolerated. Re-encoding the typed value cannot reproduce the removed keys.
Compile-fail examples and redaction tests guard both properties. The daemon
continues to resolve private prompts and provider configuration server-side.

## Compatibility fixtures

`crates/protocol/tests/fixtures` contains checked-in examples for:

- a versionless legacy request;
- a versionless legacy response;
- a current request with unknown optional fields;
- a current coded error decoded by a legacy response shape.

These fixtures cover the Phase 4 envelope migration. The broader Phase 0
golden matrix and baseline/current measurements were completed at the final
compatibility gate; see the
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
