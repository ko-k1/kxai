# Daemon throttling, HTTP: a flood of idle HTTP connections cannot exhaust the daemon

Status: complete. Initiative I-010 S2 (T-097), under the Initiative's
approval and the accepted [daemon throttling design](../../docs/core/security-model.md#daemon-throttling-design).

## Goal

The HTTP listener keeps at most 64 connections that have not yet made an
authenticated request, closing the oldest at the cap, as the TCP listener
does. S1 measured the need: hyper never closes an idle connection, and 300 of
them exhausted a 256-descriptor daemon, TCP clients included.

## Scope and non-goals

In: an HTTP waiting set of its own (a TCP flood never evicts an HTTP client
and the reverse), a `listener="tcp|http"` label on the two connection
metrics (user decision), docs, gaps row, CHANGELOG. Out: a config key, caps
on authenticated connections or SSE streams, request rates, a new error
code, audit records for evictions.

## File changes

| File | Change |
|---|---|
| `apps/kotelid/src/waiting.rs` | The set names its listener (log line); a slot can be polled for eviction (`poll_evicted`) and hands out a cloneable `SlotRelease`; `WaitingListener` wraps a `TcpListener` as an axum `Listener` whose `Io` (`WaitingStream`) holds the slot and reads EOF and fails writes once evicted; accept errors retry as `serve_tcp` does. |
| `apps/kotelid/src/server.rs` | Two sets, one per listener; `accept_retry_delay` shared. |
| `apps/kotelid/src/http.rs` | `serve_http_with` serves the `WaitingListener` with `ConnectInfo<HttpConnection>`; `require_session` releases the connection's slot on a valid session or login; `/metrics` renders both sets. |
| `apps/kotelid/src/metrics.rs` | `render_connections` takes both sets' numbers and labels them by listener. |
| `apps/kotelid/src/handler.rs` | Test call sites of the set constructor. |
| `docs/core/security-model.md`, `dev/gaps.md`, `CHANGELOG.md`, `dev/now.md`, `dev/tasks.md` | Current behavior, limits, measured flood. |

## Behavior and compatibility

A connection whose requests carry no valid token or cookie (including only
`/healthz`) stays evictable; its socket closes as an idle TCP peer's does, so
any client sees a dropped connection, no new code. The metric names stay;
their samples gain a `listener` label (unreleased, so nothing shipped
changes). No wire, persisted, or dependency change.

## Tests

- waiting: an evicted `WaitingStream` reads EOF; a released one never does.
- http: over a real socket, with capacity 1, an idle connection is closed by a
  newer one, and a connection that made an authenticated request survives
  later floods.
- metrics: both listeners rendered with labels.

## Verification

Focused tests, the full gate, and the S1 flood again: 300 idle HTTP
connections under `ulimit -n 256` while `GET /api/status` (token) and
`koteli-cli status` answer, descriptors bounded, `/metrics` counting HTTP
evictions.

## Risks

- A browser opens several keep-alive sockets before its first cookie request
  lands; at most 64 of them wait, each for milliseconds.
- An eviction mid-response of an unauthenticated request closes it; only
  unauthenticated peers are affected.

## Progress log

- 2026-11-11 — drafted under I-010's approval.
- 2026-11-11 — implemented as planned. `WaitingListener`/`WaitingStream` in
  `waiting.rs` (an evicted stream reads EOF and refuses writes),
  `HttpConnection` connect info carries the slot's `SlotRelease`, and
  `require_session` releases it on `Valid` and `Login`. The socket test
  failed against two broken builds (no release: the authenticated connection
  was evicted; reads ignoring eviction: "the oldest idle connection is
  closed"). Live (debug build, `ulimit -n 256`, 300 idle HTTP connections
  held 20 s, 62,846 opened): `/api/status` 200 under 0.01 s and
  `koteli-cli status` exit 0 in about 0.19 s at every sample; dashboard login
  303 and page 200 in about 2 ms; an event stream opened before the flood
  stayed open; 77–79 descriptors; `koteli_connections_waiting{listener="http"} 64`,
  30,380 HTTP evictions at the 10 s mark; no `Too many open files`; one
  eviction warning.
- 2026-11-11 — full gate passed (11 steps); S2 done, waiting on the feedback checkpoint.
