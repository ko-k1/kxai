---
title: Phase 7 Daemon Application Migration
last_updated: 2026-07-25
---

# Phase 7 daemon application migration

Status: **Current migration contract** as of 2026-07-25.

Phase 7 makes `kxaid` a pair of thin TCP/HTTP controllers over one
application-owned daemon facade. It intentionally changes Rust APIs and event
stream contracts; task execution, provider selectors, repository formats, and
persisted task JSON are unchanged.

## Rust API mapping

| Removed daemon API | Replacement |
|---|---|
| `kxaid::state::DaemonState` public fields | `kxai_application::daemon::DaemonApplication` service accessors |
| `kxaid::task_service::TaskService` | `kxai_application::daemon::TaskService` |
| `kxaid::subscriber::SubscriberRegistry` | connection-local `EventService::subscribe(...)` streams |
| `kxaid::runtime_bootstrap::*` | `bootstrap_daemon_runtime(...)` and owned `DaemonRuntime` |
| `kxaid::provider_health::*` | application-owned `ProviderHealth` |
| `kxaid::config::{DaemonConfig, ResolvedDaemonConfig}` | `DaemonFileConfig`, `DaemonConfigOverrides`, and `ResolvedDaemonConfig` in `kxai_application::daemon` |
| `DaemonClient::unsubscribe(subscription_id)` | `EventStream::close()` on the connection that owns the subscription |

`DaemonApplication` exposes typed task, agent, chat, event, and status use
cases. Controllers cannot access a runtime map, scheduler lock, event bus,
provider credential, or behavior factory. Runtime bootstrap and shutdown are
owned by `DaemonRuntime`; dropping it aborts the runtime task as a final
fallback.

`kxaid::state::DaemonState` and the daemon-local `state` module are removed.
Callers that need in-process access should hold an `Arc<DaemonApplication>`;
transport clients should continue to use `DaemonClient`.

## Event protocol changes

Every event journal record has a monotonically increasing `u64` cursor.

- `SubscribeParams` adds optional `cursor`, meaning the next journal cursor the
  caller needs. Omitting it starts at the current live tail.
- `SubscribeResult` now contains both `subscription_id` and `start_cursor`.
- `EventFrame` adds `cursor`. Its deserializer defaults a missing legacy cursor
  to zero, but new senders always include it.
- `SubscriptionFrame` is either an event or an `EventGapFrame`.
- `EventGap` reports the reason, requested cursor, last delivered cursor,
  oldest retained cursor, current next cursor, and `resync_required`.

The daemon subscribes to live notifications before journal replay, then
deduplicates by cursor. Broadcast lag is repaired from retained journal
records. If retention cannot repair the missing range, the stream sends one
terminal gap frame and stops. A client must refresh its task/status snapshot;
it must not continue as if the observation stream were complete.

The Rust `SubscriptionFrame::Event` variant boxes `EventFrame` to keep the enum
small. This indirection does not change JSON.

`kxai-client::EventStream` retains its
`recv() -> Result<Option<EventFrame>, ClientError>` shape. It now exposes
`start_cursor` and `last_cursor()`, and returns `ClientError::EventGap` for a
terminal gap. `subscribe_events_from(filter, cursor)` opens an explicit replay
subscription.

## HTTP and SSE changes

The HTTP server is always started on loopback with the daemon. `http_port`
selects its port; it does not enable or disable HTTP.

- TCP and HTTP task/status handlers call the same application services and
  return the same typed status/task representations.
- `GET /api/tasks/{id}` is the task-detail route.
- Malformed JSON and identifiers use the same stable protocol error category
  as TCP, returned as a JSON `{code, message}` body.
- SSE `id` is the event journal cursor, not a connection-local sequence.
- `?cursor=N` requests the next cursor `N`.
- `Last-Event-ID: N` resumes at `N + 1` when no query cursor is supplied.
- SSE event data is a cursor-bearing `EventFrame` (`subscription_id` is zero
  for SSE). A terminal `gap` event carries `EventGap` and closes the stream.

## Configuration and lifecycle changes

Daemon configuration resolution is application-owned and uses:

1. built-in defaults;
2. strict `.kxai/kxai.toml`;
3. explicit CLI overrides.

The default provider is `mock`. Unknown or malformed TOML, malformed
`.kxai/.env`, zero workers/context, unusable or colliding TCP/HTTP ports,
non-finite temperature, and an unsafe compaction threshold are startup errors.
Debug output redacts API keys from file, override, and resolved configuration.

Both listeners are bound before runtime startup and before endpoint files are
published. Shutdown signals HTTP/SSE, stops TCP acceptance, aborts and joins
connection/subscription tasks, asks the runtime to stop, and joins its task.
Project and user endpoint files are removed only if they still identify the
stopping process, so a newer daemon endpoint is preserved.

## Compatibility notes

Legacy protocol envelopes remain readable. The added event/status fields are
additive for tolerant JSON clients, but clients that deserialize exact
subscription results or SSE event bodies must migrate in this release.
Malformed daemon configuration no longer logs a warning and silently falls
back; that behavior hid operator errors and is intentionally removed.

No credential is included in daemon status, profile DTOs, event frames, HTTP
errors, or test fixtures.

## Verification

Phase 7 adds direct coverage for:

- strict config precedence, malformed input, port validation, mock defaults,
  and secret redaction;
- replay/live cursor order, filtered cursor advancement, recoverable broadcast
  lag, terminal retention gaps, and subscriber lifetime counts;
- TCP acknowledgement ordering and TCP/HTTP controller conformance;
- typed client subscription acknowledgements and explicit gap errors;
- live TCP subscription and HTTP SSE cleanup during shutdown;
- runtime bootstrap/join, coherent status task counts, credential-free status,
  and conditional endpoint cleanup.

See [Architecture](../architecture/architecture.md),
[Configuration](../architecture/configuration.md), and
[Interaction Model](../agents/interaction-model.md) for the current contract.
