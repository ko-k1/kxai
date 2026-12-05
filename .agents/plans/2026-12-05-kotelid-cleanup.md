# kotelid cleanup: one copy of each path, no per-frame stall, predicted bugs fixed

Status: complete — 2026-12-05 (the gate's workspace cargo steps left to CI; see the log)

## Goal

`kotelid` keeps one implementation of each duplicated path, answers a request
without the ~90 ms Nagle/delayed-ACK stall its framing caused, and fixes the
predicted bugs below, each behavior change shown by a test seen failing first.

## Evidence gathered before planning

A scratch `kotelid` (own `HOME`, mock provider), 40 `daemon_status` round
trips per row, median:

| Client framing | Median |
|---|---|
| as `koteli-client` frames (two writes, Nagle on) | 91.4 ms |
| one write per frame | 44.4 ms |
| one write, `TCP_NODELAY` | 44.1 ms |
| one write, `TCP_NODELAY`, immediate ACKs | 0.22 ms |

`koteli_protocol::frame::send_frame` writes the 4-byte header and the body
separately, and no socket sets `TCP_NODELAY`, so each direction's body waits
for the peer's delayed ACK.

## Scope

- In: `apps/kotelid/`, `crates/protocol/src/frame.rs` (approved), `CHANGELOG.md`.
- Out: compatibility bridges (all still in `[Unreleased]`), the client-token
  stamp race and two daemons per project (found, not fixed), log rotation.

## Changes

| Slice | Files | Change |
|---|---|---|
| S1 | `server.rs`, `crates/protocol/src/frame.rs` | `TCP_NODELAY` on accepted sockets; one write per frame |
| S2 | `handler/*.rs`, `handler.rs` | one reply helper, method parsed once, one delta-forwarding loop, unreachable refusal arms collapsed, `unwrap_or_default` and `let _` on sends removed |
| S3 | `handler/session.rs` | forwarded request moves its params instead of cloning them three times |
| S4 | `endpoint/file.rs`, `auth.rs`, `client_tokens.rs`, `remote_tls.rs`, `endpoint.rs` | one private-file writer, one hex helper, one clock; token cache not cloned per check |
| S5 | `server.rs`, `config.rs`, `http.rs`, `waiting.rs` | one server list and setup-error path; `Cli { overrides, daemonize }`; `serve_http` test-only; SSE uses the shutdown helper |
| S6 | `metrics.rs` | task states counted in one pass; `render` split into sections; output byte-identical |
| S7 | per fix | a: shutdown closes a connection following a turn; b: `--daemonize` stops a child it reports failed; c: health probe bounded; d: log tail reads only the end; e: per-connection logs at debug; f: last use recorded at most once a minute |

## Behavior and compatibility

Wire bytes, persisted formats, and config keys unchanged. `kotelid`'s library
items `Cli` and `serve_http` change shape (no other crate depends on it).
User-visible: S1 latency, S7 a–f.

## Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| a frame is one write | unit (`frame.rs`) | counting writer sees 1 / old code sees 2 |
| accepted sockets have `TCP_NODELAY` | unit (`server.rs`) | `nodelay()` true / false without the call |
| request round trip | real binaries | latency probe before/after |
| dispatch error codes unchanged | unit | table test added before S2 |
| `/metrics` output unchanged | unit | golden test added before S6 |
| S7 a–f | unit/integration | each seen failing without its fix |

## Verification

`cargo test -p kotelid -p koteli-protocol -p koteli-client`,
`scripts/check_dependency_boundaries.py`, `gate.py`, the latency probe on the
rebuilt binaries.

## Risks and rollback

Each slice is its own commit; revert the commit. S7 e and f are opt-in
behavior changes in commits of their own.

## Approvals needed

Given 2026-12-05 ("approve"): `crates/protocol/src/frame.rs`, `kotelid`
library shape, S7 e and f.

## Progress log

- 2026-12-05 — plan agreed; worktree `refactor/kotelid-cleanup` from `origin/dev` 81b9d1ca.
- S1 `015a147f`: probe on the real daemon, a split-write client 91 ms → 44 ms per
  round trip (its own Nagle stall remains), a one-write client 0.24 ms; `koteli-client`
  sends through `frame::send_frame`, so it is a one-write client.
- S2 `cab2b673`, with `0dd8c232` (found while extracting the delta loop: a stream
  whose client dropped kept its session attachment counted). Dropped from the
  plan: the "unreachable" `PermissionDenied` refusal arms stay as defensive answers.
- S3 `5cebc050`; S4 `12e867f7`.
- S5 `daf509ee`: real binary checked, SIGTERM exit removes the endpoint and token
  files; a setup error exits 1 without publishing an endpoint.
- S6 `751299be`: deviation, the golden test was a temporary dump of all four
  renderers on a rich input, compared byte for byte (223 lines, identical) and
  removed, not a committed golden string; the per-family tests stay.
- S7 f `0455c2a5`, a `c42c7e52` (SIGTERM during a waiting stream 2.02 s → 0.01 s on
  the real daemon), c `cd70b7f2`, b `528944aa` (real `--daemonize` success path
  checked; the failure path on a real child only by the Unix `sleep` test), d
  `733f44be` (real failed launch: the tail was empty, now shows
  `Address already in use`), e `689b3170`.
- Verification: `kotelid` 98, `koteli-protocol` 101 + 15 + 3, `koteli-client` 49
  passed; focused clippy `-D warnings` clean; fmt, boundaries, dependency graph,
  links, docs, agent files, and script tests pass. Not run locally: the gate's
  workspace check, clippy, and test, because `/home` was full (a focused test
  build hit ENOSPC); left to CI.
- Found, not fixed (follow-ups): `clients.json` stamp race between two daemons
  writing within one stamp; two daemons for one project overwrite each other's
  endpoint record.
