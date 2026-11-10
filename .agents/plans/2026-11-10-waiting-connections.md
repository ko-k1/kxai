# Daemon throttling S2: a flood of waiting connections cannot exhaust the daemon

Status: complete — 2026-11-10

Initiative I-005 Slice S2 ([now](../../dev/now.md)), task T-088. Design:
[daemon throttling](../../docs/core/security-model.md#daemon-throttling-design),
accepted 2026-11-10 with all four decisions.

## Goal

`serve_tcp` keeps at most 64 connections waiting to authenticate; a new
connection past that closes the oldest waiting one. Authenticated
connections are never closed by it. `GET /metrics` shows how many wait and
how many were evicted.

## Scope

- In: a waiting-connection set in `kotelid`; the TCP handler leaves it on
  authentication and closes when evicted; two metrics; a rate-limited warning.
- Out: HTTP connections, config keys, request rates, authenticated caps
  (`now.md` Deferred).

## Changes

| File | Change and why |
|---|---|
| `apps/kotelid/src/waiting.rs` (new), `apps/kotelid/src/lib.rs` | `WaitingConnections`: a capped, oldest-first set of slots; a slot is told when it is evicted; it leaves on authentication or drop; counts waiting and evicted. |
| `apps/kotelid/src/server.rs` | One set shared by the TCP accept loop (each connection gets a slot) and the HTTP state (for metrics). |
| `apps/kotelid/src/handler.rs` | While unauthenticated, an eviction closes the connection; authentication releases the slot. |
| `apps/kotelid/src/http.rs`, `apps/kotelid/src/metrics.rs` | `koteli_connections_waiting` (gauge) and `koteli_connections_evicted_total` (counter). |
| `docs/core/security-model.md`, `CHANGELOG.md` | Current behavior. |
| `dev/now.md`, `dev/tasks.md`, `dev/gaps.md` | Slice, task, and gap state. |

## Behavior and compatibility

- Wire: none; an evicted peer's socket closes, as an unauthenticated peer's
  does today.
- Metrics: two new names, additive.
- No dependency, no config key.

## Tests

| Behavior | Boundary | Check |
|---|---|---|
| Past the cap the oldest waiting slot is evicted; the newest stays | unit | eviction order and counts |
| An authenticated or dropped slot leaves the set and is never evicted | unit | counts |
| An evicted unauthenticated connection is closed; an authenticated one survives later floods | kotelid connection test | socket reads |
| The metrics render the two numbers | metrics unit | text |

## Verification

Focused tests and the full gate. Live: the S1 measurement again, a scratch
`kotelid` under `ulimit -n 256` with 300 held idle connections:
`koteli-cli status` must answer during the flood, and `/metrics` must show
the evictions.

## Progress log

- 2026-11-10 — drafted under I-005's approval and the accepted design.
- 2026-11-10 — implemented. `serve_http` keeps its signature and delegates
  to `serve_http_with`, which takes the shared set; `metrics::render` is
  unchanged and `render_connections` is appended. Live (debug build,
  `ulimit -n 256`, 300 idle connections held 20 s, 9,035 opened): `status`
  exit 0 in about 0.19 s at every sample; `/metrics` showed
  `koteli_connections_waiting 64` and `koteli_connections_evicted_total`
  4750, 6374, 7791, then 8971; the daemon held 76 descriptors; no `Too many
  open files`; one eviction warning. In S1 the same flood gave exit 3
  throughout and 16 accept failures.
