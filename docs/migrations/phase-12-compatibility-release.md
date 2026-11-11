---
title: Phase 12 compatibility release migration
tags: [migration, compatibility, rust-api, protocol, endpoint, config, session]
related: [../architecture/project-structure.md, ../architecture/configuration.md]
priority: required
reading_order: 9
---

# Phase 12 compatibility release migration

Status: **Current — signed-off refactor migration contract for the 0.1.0
compatibility release candidate** as of 2026-07-26.

This guide consolidates the breaking refactor migrations from 0.0.x. It does
not introduce a second compatibility path: the detailed phase guides remain
the source for behavior rationale and tests.

## Compatibility summary

| Surface | Current writer/API | Legacy behavior in 0.1.0 |
|---|---|---|
| Rust package paths | Layer-owned paths below | Safe endpoint aliases and shared protocol definition bridge only; other removed paths fail to compile |
| Runtime state | `RuntimeHandle` and `RuntimeSnapshot` | Public task/agent lock accessors are removed |
| Validation | `WorkspaceView` plus hash-bearing `ValidationReport` | The task-only validation contract is removed |
| RPC envelope | protocol version 1 | Versionless version-0 envelopes remain readable |
| Endpoint record | endpoint schema 1 | Legacy port records remain readable as loopback endpoints |
| Daemon config | strict `.koteli/koteli.toml`; provider defaults to `mock` | No silent fallback for malformed/unknown config |
| TUI session | schema version 1 | Bare index and legacy message lines migrate on successful load |

## Rust package and type paths

### Domain ports and model values

| Removed/old path | Current path |
|---|---|
| `koteli_infrastructure::repository::Repository` | `koteli_core::repository::Repository` |
| `koteli_infrastructure::repository::WorkspaceRepository` | `koteli_core::repository::WorkspaceRepository` |
| `koteli_infrastructure::validation::{ValidationPipeline, ValidationReport}` | `koteli_core::validation::{ValidationPipeline, ValidationReport}` |
| `koteli_infrastructure::workflow::{WorkflowDriver, WorkflowResult}` | `koteli_core::workflow::{WorkflowDriver, WorkflowResult}` |
| `koteli_infrastructure::llm::{SamplingBackend, Conversation, Message, MessageRole, Response}` | `koteli_core::model::{SamplingBackend, Conversation, Message, MessageRole, Response}` |
| `koteli_infrastructure::llm::context::*` | `koteli_core::model::context::*` |
| infrastructure-owned chat DTOs | `koteli_core::chat` and `koteli_core::tool` |

### Concrete adapters

| Removed path/name | Current path/name |
|---|---|
| `koteli_infrastructure::llm::*` | `koteli_infrastructure::model::*` |
| `koteli_infrastructure::chat::SamplingChatBackend` | `koteli_infrastructure::model::SamplingChatBackend` |
| `koteli_infrastructure::chat_tools::*` | `koteli_infrastructure::tools::*` |
| `koteli_infrastructure::fs_repo::FilesystemRepository` | `koteli_infrastructure::repository::FilesystemRepository` |
| `koteli_infrastructure::capability::CapabilityEnforcer` | `koteli_infrastructure::repository::CapabilityEnforcer` |
| `koteli_infrastructure::sandbox::*` | `koteli_infrastructure::repository::store::*` |
| `SandboxConfig` | `RepositoryStoreConfig` |
| `MockRepository` | `InMemoryRepository` |
| `MockValidationPipeline` | `BaselineValidationPipeline` |
| `MockWorkflowDriver` | `TransactionalWorkflowDriver` |
| `MockBackend` | `OfflineBackend` |

The production `mock` provider selector is retained as a configuration value;
it constructs the behavior-named `OfflineBackend`. Programmable fakes remain
under `cfg(test)`/`test_support`.

### Agent and application composition

| Removed API | Current API |
|---|---|
| `koteli_agents::AppBehaviorFactory` | `koteli_application::ApplicationBehaviorFactory` |
| `koteli_agents::WorkerAgent` | `koteli_agents::CodeWorkerAgent` |
| `WorkerAgent::new_with_prepared_repository(...)` | `CodeBehaviorFactory::create(CodeWorkerInput)` |
| `factory.set_runtime(runtime, event_bus)` | one-shot `factory.install_runtime(runtime)?` |
| chat-backend tuple | `ResolvedChatBackend` |
| executable-owned daemon bootstrap | `koteli_application::daemon::bootstrap_daemon_runtime(...)` |
| public daemon state fields/controllers | `DaemonApplication` services |

`CodeWorkerInput` must be complete and valid at construction. Callers no
longer create a partially configured worker and mutate runtime/repository
state afterward.

### Protocol DTO ownership

Transport consumers import request/response/task/status/profile/provider and
subscription DTOs from `koteli_protocol`, which defines them. The
`koteli_shared::protocol` compatibility modules that briefly re-exported these
types have been removed: the crate cycle they were introduced to avoid was not
possible, because `koteli-protocol` already depends on `koteli-shared` and the
DTOs only ever borrowed downward. Rust paths are unchanged — every type is
still reached as `koteli_protocol::<Type>` — and the wire format is untouched.

Raw RPC strings outside `koteli-protocol::RpcMethod` are unsupported in
production code.

## Runtime handle migration

The runtime is the only writer of task, scheduler, running-agent, and mailbox
state. Replace direct access such as `tasks_arc()` and
`running_agents_arc()` with:

```rust
let handle: RuntimeHandle = runtime.handle();
let snapshot: RuntimeSnapshot = handle.snapshot().await?;

let task = snapshot.task(task_id);
let all_tasks = snapshot.tasks();
let agents = snapshot.running_agents();
let queued = snapshot.queued_count();
let running = snapshot.running_count();
```

Mutations go through typed handle/application operations:

- `RuntimeHandle::submit_task`;
- `RuntimeHandle::submit_child_task` for a validated running parent;
- `RuntimeHandle::cancel_task`;
- `RuntimeHandle::send_to_agent`;
- `RuntimeHandle::shutdown`.

The handle returns `RuntimeError` when the runtime is unavailable, a response
is dropped, input is invalid, or an invariant rejects the command. Observation
events are not a replacement query or completion channel.

## Validation API migration

Validation now receives the exact proposed workspace:

```rust
async fn validate(
    &self,
    workspace: &WorkspaceView,
    task: &Task,
) -> Result<ValidationReport, SystemError>;
```

Construct `WorkspaceView` with `WorkspaceView::try_new(changes)`. Modify and
delete changes must include the Blake3 hash of the original bytes; create
changes must not. Duplicate, escaping, reserved, malformed, and rename
operations fail before validation commands run.

Every validator returns:

- `ValidationResult.status` as `Passed`, `Failed`, or `Skipped`;
- `ValidationReport.validated_hashes` matching
  `workspace.expected_hashes()`.

`Skipped` is not `Passed`. Workflow accepts a report only when no check failed
and the validated hash map equals the exact proposal map. Validation commands
run in an isolated materialized directory, and commit rechecks original and
proposed hashes.

## Protocol version 1

Current request/response constructors emit `protocol_version: 1`. A missing
field decodes as legacy version 0. This release accepts versions 0 and 1;
other versions fail with `error_code: "invalid_request"` and an explicit
unsupported-version message.

Current failures may also carry stable `error_code` values:

`invalid_request`, `method_not_found`, `not_found`, `conflict`,
`permission_denied`, `provider`, and `internal`.

Version-0 clients may fall back to the legacy error string. Version-1 clients
should branch on `error_code` and validate response IDs and result shapes.
Frames remain four-byte little-endian length-prefixed JSON and are limited to
16 MiB.

Event subscriptions add cursor checkpoints and explicit terminal gaps.
Legacy `EventFrame` values without `cursor` decode with cursor zero. After an
`EventGap`, refresh authoritative snapshots and resume from
`SubscriptionCheckpoint::after_resync(...)`; do not continue as though event
history were complete.

## Endpoint record schema 1

The canonical record is `.koteli/daemon.json`:

```json
{
  "host": "127.0.0.1",
  "port": 42137,
  "pid": 12345,
  "version": "0.1.0",
  "endpoint_version": 1,
  "protocol_version": 1,
  "instance_id": "opaque-instance-id",
  "started_at_unix_ms": 1785030000000,
  "project_root": "diagnostic/path"
}
```

Clients retain the complete `DaemonEndpoint`, including its host, for task,
chat, subscription, reconnect, and resync operations.

Legacy records containing only `pid`, `port`, and `version` remain readable
as endpoint version 0 with host `127.0.0.1`. Future endpoint versions are
rejected with `UnsupportedEndpointVersion`. Current writers emit only schema
1 using a flushed same-directory temporary file and atomic replacement.
Shutdown removes records only when instance identity still matches.

The endpoint helper aliases below are deprecated for this migration release:

| Deprecated | Current |
|---|---|
| `DaemonInfo` | `DaemonEndpoint` |
| `default_daemon_info()` | `default_daemon_endpoint()` |
| `daemon_port_path()` | `daemon_endpoint_path()` |
| `read_port_file()` | `read_endpoint_file()` |

The write and remove helpers (`write_port_file()`, `write_user_port_file()`,
`remove_port_file_if_matches()`, `remove_user_port_file()`, and their
`*_endpoint_file` replacements) are gone from `koteli-client` entirely.
Publishing an endpoint is the daemon's job and now lives in `kotelid`; the
client reads records but never writes them.

## Configuration migration

The canonical file is `.koteli/koteli.toml`; the earlier
`.koteli/config.toml` path is not read. Rename the file before starting 0.1.0.
All fields are optional and the built-in provider default is `mock`, so an
empty project starts with deterministic offline model behavior and an
in-memory repository.

Precedence is:

1. explicitly supplied CLI options;
2. `.koteli/koteli.toml`;
3. built-in defaults.

Unknown keys, malformed TOML, malformed `.koteli/.env`, zero workers/ports,
equal TCP/HTTP ports, invalid thresholds/temperature/context windows, and
unsafe repository paths fail startup clearly. They do not warn and silently
fall back. Remote providers still require valid provider settings and
credentials; a provider readiness failure remains visible while daemon status
stays available.

## TUI session schema 1

Back up `.koteli/session/` before upgrading if downgrade is possible.

The session index is now:

```json
{"version":1,"sessions":[]}
```

Each `messages.jsonl` line is:

```json
{"version":1,"stored":{"timestamp":"...","message":{},"agent":"Ask","model":"...","token_usage":0}}
```

Compaction archives are versioned structured JSON documents. Existing raw
`.jsonl` archives are preserved without destructive rewriting.

Startup reads and migrates:

- the legacy bare index array;
- unversioned `StoredMessage` JSONL lines;
- legacy `{role, content, ...}` lines;
- the old fixed `sessions.json.tmp` recovery case.

A successful migration preserves visible messages, compact head, cumulative
usage and telemetry, agent/model selection, auto-compaction override, and
compaction metadata. Unsupported future versions and malformed non-empty
records fail explicitly and leave source data in place. Appends and
compactions use a versioned multi-file transaction manifest with idempotent
startup recovery.

Older binaries do not understand schema 1; downgrade requires restoring the
backup.

## CLI and UI behavior notes

- The Cargo package is `koteli-cli`; its installed executable is `koteli`.
  Workspace invocations use `cargo run -p koteli-cli -- ...`.
- CLI exits are stable: `0` success, `1` internal, `2` invalid input, `3`
  unavailable daemon/stream, `4` unsupported, `5` operation/task failure.
- TUI chat/event/provider streams now use bounded channels; callers must
  receive concurrently when a turn can fill a channel.
- The TUI theme module is `crate::theme`, not `crate::view::theme`.
- GUI manual connections and all later operations reuse the same active
  complete endpoint.

## Detailed guides

The per-phase migration guides (Phases 2–11) were retired after the 0.1.0
sign-off. This consolidated guide is the retained migration contract for all
supported Rust, wire, endpoint, configuration, and persisted session
migrations.

## Verification

Signed off on Microsoft Windows 11 Pro 10.0.26200 with Rust/Cargo 1.97.1
(`x86_64-pc-windows-msvc`) on 2026-07-26:

- `cargo test --workspace`: 640 passed, 3 ignored, across 32 suites;
- `cargo test -p koteli-cli --all-targets`: 47 passed across 3 suites;
- `cargo test -p koteli-gui --all-targets`: 10 passed;
- `cargo test -p koteli-semantic`: 6 passed across 2 suites;
- workspace all-target check and strict Clippy with project warnings denied;
- release workspace build and four Criterion benchmark groups;
- dependency/source boundaries and generated dependency graph freshness;
- 209 repository-local links across 62 Markdown files;
- formatting and diff hygiene;
- three serial hermetic Windows ConPTY terminal scenarios.

See the [Phase 0/12 performance evidence](../quality/phase-12-performance-baseline.md)
for paired baseline/current benchmarks, release binary sizes, retained-memory
measurements, coverage, reproduction commands, and the explicit acceptance of
transactional session-persistence costs.
The only toolchain notice is the upstream future-incompatibility report for
`proc-macro-error2 v2.0.1`.

## Related documents

- [Project structure](../architecture/project-structure.md)
- [Configuration](../architecture/configuration.md)
