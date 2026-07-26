---
title: Phase 12 Compatibility Release Migration
tags: [migration, compatibility, rust-api, protocol, endpoint, config, session]
related: [../architecture/project-structure.md, ../architecture/configuration.md, phase-2-workspace-security.md, phase-4-protocol-decomposition.md, phase-8-typed-client-discovery.md, phase-10-tui-state-persistence.md]
priority: required
reading_order: 9
---

# Phase 12 compatibility release migration

Status: **Signed-off refactor migration contract for the 0.1.0 compatibility
release candidate** as of 2026-07-26.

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
| Daemon config | strict `.kxai/kxai.toml`; provider defaults to `mock` | No silent fallback for malformed/unknown config |
| TUI session | schema version 1 | Bare index and legacy message lines migrate on successful load |

## Rust package and type paths

### Domain ports and model values

| Removed/old path | Current path |
|---|---|
| `kxai_infrastructure::repository::Repository` | `kxai_core::repository::Repository` |
| `kxai_infrastructure::repository::WorkspaceRepository` | `kxai_core::repository::WorkspaceRepository` |
| `kxai_infrastructure::validation::{ValidationPipeline, ValidationReport}` | `kxai_core::validation::{ValidationPipeline, ValidationReport}` |
| `kxai_infrastructure::workflow::{WorkflowDriver, WorkflowResult}` | `kxai_core::workflow::{WorkflowDriver, WorkflowResult}` |
| `kxai_infrastructure::llm::{SamplingBackend, Conversation, Message, MessageRole, Response}` | `kxai_core::model::{SamplingBackend, Conversation, Message, MessageRole, Response}` |
| `kxai_infrastructure::llm::context::*` | `kxai_core::model::context::*` |
| infrastructure-owned chat DTOs | `kxai_core::chat` and `kxai_core::tool` |

### Concrete adapters

| Removed path/name | Current path/name |
|---|---|
| `kxai_infrastructure::llm::*` | `kxai_infrastructure::model::*` |
| `kxai_infrastructure::chat::SamplingChatBackend` | `kxai_infrastructure::model::SamplingChatBackend` |
| `kxai_infrastructure::chat_tools::*` | `kxai_infrastructure::tools::*` |
| `kxai_infrastructure::fs_repo::FilesystemRepository` | `kxai_infrastructure::repository::FilesystemRepository` |
| `kxai_infrastructure::capability::CapabilityEnforcer` | `kxai_infrastructure::repository::CapabilityEnforcer` |
| `kxai_infrastructure::sandbox::*` | `kxai_infrastructure::repository::store::*` |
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
| `kxai_agents::AppBehaviorFactory` | `kxai_application::ApplicationBehaviorFactory` |
| `kxai_agents::WorkerAgent` | `kxai_agents::CodeWorkerAgent` |
| `WorkerAgent::new_with_prepared_repository(...)` | `CodeBehaviorFactory::create(CodeWorkerInput)` |
| `factory.set_runtime(runtime, event_bus)` | one-shot `factory.install_runtime(runtime)?` |
| chat-backend tuple | `ResolvedChatBackend` |
| executable-owned daemon bootstrap | `kxai_application::daemon::bootstrap_daemon_runtime(...)` |
| public daemon state fields/controllers | `DaemonApplication` services |

`CodeWorkerInput` must be complete and valid at construction. Callers no
longer create a partially configured worker and mutate runtime/repository
state afterward.

### Protocol DTO ownership

Transport consumers import request/response/task/status/profile/provider and
subscription DTOs from `kxai_protocol`. The current focused protocol modules
are definition-compatible with matching `kxai_shared::protocol` modules to
avoid a crate cycle during this migration release. New production consumers
must use `kxai_protocol`; the dependency checker rejects the old shared path
outside the compatibility owner.

Raw RPC strings outside `kxai-protocol::RpcMethod` are unsupported in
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

The canonical record is `.kxai/daemon.json`:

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
| `write_port_file()` | `write_endpoint_file()` |
| `write_user_port_file()` | `write_user_endpoint_file()` |
| `remove_port_file_if_matches()` | `remove_endpoint_file_if_matches()` |
| `remove_user_port_file()` | `remove_user_endpoint_file()` |

## Configuration migration

The canonical file is `.kxai/kxai.toml`; the earlier
`.kxai/config.toml` path is not read. Rename the file before starting 0.1.0.
All fields are optional and the built-in provider default is `mock`, so an
empty project starts with deterministic offline model behavior and an
in-memory repository.

Precedence is:

1. explicitly supplied CLI options;
2. `.kxai/kxai.toml`;
3. built-in defaults.

Unknown keys, malformed TOML, malformed `.kxai/.env`, zero workers/ports,
equal TCP/HTTP ports, invalid thresholds/temperature/context windows, and
unsafe repository paths fail startup clearly. They do not warn and silently
fall back. Remote providers still require valid provider settings and
credentials; a provider readiness failure remains visible while daemon status
stays available.

## TUI session schema 1

Back up `.kxai/session/` before upgrading if downgrade is possible.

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

- The Cargo package is `kxai-cli`; its installed executable is `kxai`.
  Workspace invocations use `cargo run -p kxai-cli -- ...`.
- CLI exits are stable: `0` success, `1` internal, `2` invalid input, `3`
  unavailable daemon/stream, `4` unsupported, `5` operation/task failure.
- TUI chat/event/provider streams now use bounded channels; callers must
  receive concurrently when a turn can fill a channel.
- The TUI theme module is `crate::theme`, not `crate::view::theme`.
- GUI manual connections and all later operations reuse the same active
  complete endpoint.

## Detailed guides

- [Phase 2 workspace/security](phase-2-workspace-security.md)
- [Phase 3 package skeleton](phase-3-package-skeleton.md)
- [Phase 4 protocol](phase-4-protocol-decomposition.md)
- [Phase 5 infrastructure adapters](phase-5-infrastructure-adapters.md)
- [Phase 6 agent behaviors](phase-6-agent-behaviors.md)
- [Phase 7 daemon application](phase-7-daemon-application.md)
- [Phase 8 typed client/discovery](phase-8-typed-client-discovery.md)
- [Phase 9 CLI adapters](phase-9-cli-adapters.md)
- [Phase 10 TUI state/persistence](phase-10-tui-state-persistence.md)
- [Phase 11 GUI/semantic quarantine](phase-11-gui-semantic-quarantine.md)

## Verification

Signed off on Microsoft Windows 11 Pro 10.0.26200 with Rust/Cargo 1.97.1
(`x86_64-pc-windows-msvc`) on 2026-07-26:

- `cargo test --workspace`: 640 passed, 3 ignored, across 32 suites;
- `cargo test -p kxai-cli --all-targets`: 47 passed across 3 suites;
- `cargo test -p kxai-gui --all-targets`: 10 passed;
- `cargo test -p kxai-semantic`: 6 passed across 2 suites;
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
