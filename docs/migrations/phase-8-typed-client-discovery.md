---
title: Phase 8 Typed Client and Discovery Migration
last_updated: 2026-07-26
---

# Phase 8 typed client and discovery migration

Status: **Current migration contract** as of 2026-07-26.

Phase 8 makes daemon communication endpoint-correct and protocol-strict. A
client now retains the complete `DaemonEndpoint` that it connected to and
reuses that host and port for request, chat, and subscription sockets.
Endpoint discovery is deterministic and diagnostic rather than silently
ignoring malformed state.

This phase changes Rust APIs and the JSON written to `daemon.json`. Legacy
endpoint JSON remains readable for one migration release. RPC method names,
request parameter spellings, and task/provider/session persistence are
unchanged.

## Rust API mapping

| Previous API | Current API |
|---|---|
| `DaemonInfo` | `DaemonEndpoint` (`DaemonInfo` is a deprecated alias for one migration release) |
| `default_daemon_info()` | `default_daemon_endpoint()` |
| `daemon_port_path(root)` | `daemon_endpoint_path(root)` |
| `write_port_file(root, endpoint)` | `write_endpoint_file(root, endpoint)` |
| `write_user_port_file(endpoint)` | `write_user_endpoint_file(endpoint)` |
| `remove_port_file_if_matches(root, endpoint)` | `remove_endpoint_file_if_matches(root, endpoint)` |
| `remove_user_port_file(endpoint)` | `remove_user_endpoint_file(endpoint)` |
| `read_port_file(path)` | `read_endpoint_file(path)` |
| port-only connection state | retained `DaemonEndpoint`; use `DaemonClient::endpoint()` |
| manual cursor arithmetic followed by `subscribe_events_from` | `EventStream::checkpoint()`, `EventStream::reconnect()`, or `DaemonClient::resume_events(...)` |
| post-gap continuation without a snapshot | rebuild snapshots, then use `SubscriptionCheckpoint::after_resync(filter, &gap)` and `DaemonClient::resume_events(...)` |

The old discovery function names remain deprecated wrappers for one migration
release. `DaemonClient::port()` remains a compatibility accessor for display
code, but connection ownership must use `endpoint()`.

The client-local `transport` module and its `send_frame_tcp`,
`send_frame_raw`, and `recv_frame_stream` helpers are removed. Framing is
owned by `kxai-protocol`; client connection mechanics are private. Callers
should use typed `DaemonClient` operations rather than send protocol frames
through client helpers. The catch-all `UnexpectedResponse` error is replaced
by `ClientError::ProtocolViolation(ProtocolViolation::...)` variants that
identify the failed invariant.

## Endpoint file schema

The daemon atomically writes the current schema to the project endpoint and,
when a platform user-state directory exists, the user-wide endpoint:

```json
{
  "host": "127.0.0.1",
  "port": 42137,
  "pid": 12345,
  "version": "0.1.0",
  "endpoint_version": 1,
  "protocol_version": 1,
  "instance_id": "12345-1784995200000000000",
  "started_at_unix_ms": 1784995200000,
  "project_root": "C:\\work\\project"
}
```

`host` and `port` are the actual bound TCP address. `pid`, daemon `version`,
opaque `instance_id`, startup time, and `project_root` are diagnostic
identity. `endpoint_version` versions this persisted JSON; the optional
`protocol_version` describes the RPC protocol emitted by the daemon.

Writes use a temporary file in the destination directory, flush it, and
atomically replace `daemon.json`. Shutdown removes a file only when its
instance identity still matches the stopping daemon. A replacement survives
PID and port reuse.

Legacy JSON such as:

```json
{"pid":12345,"port":42137,"version":"0.0.10"}
```

continues to load with `host = "127.0.0.1"` and
`endpoint_version = 0`. Clients reject a future endpoint schema with
`UnsupportedEndpointVersion`; malformed, unreadable, empty-host, or zero-port
records are reported as discovery issues. Only the current schema can be
written.

## Discovery order

`DaemonClient::connect(start_dir)` evaluates candidates in this exact order:

1. `.kxai/daemon.json` in `start_dir`, then each parent directory up to the
   filesystem root, nearest first;
2. one platform user-wide endpoint;
3. the conventional fallback `127.0.0.1:42137`.

The user-wide path is selected as follows:

- Windows: `%LOCALAPPDATA%\kxai\daemon.json`, falling back to
  `%APPDATA%\kxai\daemon.json`;
- Unix: `$XDG_RUNTIME_DIR/kxai/daemon.json`, then
  `$XDG_STATE_HOME/kxai/daemon.json`, then
  `$HOME/.local/state/kxai/daemon.json`.

Duplicate host/port candidates retain their highest-precedence source.
Malformed or unreadable project/user files do not hide lower-precedence valid
candidates. If no candidate connects, the final error lists connection
failures and every skipped endpoint-file diagnostic.

## Strict protocol behavior

The current client is single-flight per request connection. It therefore
treats all of the following as terminal errors for that operation:

- a response ID different from the request ID;
- a subscription frame where a response is required, or another wrong frame
  shape;
- a response using a protocol version newer than the client supports;
- a success response with a missing or incorrectly typed result;
- a chat delta for a different request ID;
- an event/gap frame for a different subscription ID;
- malformed JSON, an oversized frame, or disconnect before the response.

Frames are never skipped to search for a later matching frame. During
`EventStream::close`, event/gap frames that arrive before the unsubscribe
acknowledgement are queued and remain readable, so acknowledgement ordering
does not discard events.

## Disconnect, reconnect, and gap recovery

For an ordinary disconnect:

1. call `EventStream::checkpoint()` before replacing the stream;
2. reconnect with `EventStream::reconnect()` to reuse the original endpoint,
   or pass the checkpoint to `DaemonClient::resume_events(...)`;
3. the checkpoint cursor is the next event not yet delivered.

For `ClientError::EventGap(gap)`, event history is incomplete and ordinary
reconnect is not sufficient:

1. refresh the task/status snapshots required by the consumer;
2. create
   `SubscriptionCheckpoint::after_resync(original_filter, &gap)`;
3. resume through the active client.

The post-resynchronization cursor is exactly `gap.next_cursor`. Replaying from
`last_delivered_cursor + 1` after a terminal retention gap would request data
the daemon has already declared unavailable.

## Verification

Phase 8 adds direct coverage for:

- legacy and current endpoint files, future-schema rejection, atomic
  replacement, and instance-safe cleanup;
- nearest-project, parent-project, user-wide, default, malformed, stale, and
  duplicate discovery candidates;
- non-default host use by client subscriptions and TUI chat;
- response, chat-delta, and subscription ID validation;
- wrong frame shapes, invalid typed results, unsupported versions, malformed
  and oversized frames, and disconnects;
- queued frames during unsubscribe;
- ordinary checkpoints/reconnect and explicit post-gap snapshot-resync
  checkpoints.

The completed phase gate passes formatting, dependency/source boundaries,
workspace all-target compilation, strict Clippy, 555 workspace tests across 22
suites, 274 focused client/daemon/TUI tests, a separate `kxai-gui` check, and
diff hygiene on the current Windows toolchain. Cargo reports only the upstream
future-incompatibility notice for `proc-macro-error2 v2.0.1`.

See [Architecture](../architecture/architecture.md),
[Interaction Model](../agents/interaction-model.md), and
[Self-Contained](../operations/self-contained.md) for the current contract.
