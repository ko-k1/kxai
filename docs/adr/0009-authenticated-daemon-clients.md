---
title: "ADR-0009: Authenticated Daemon Clients"
tags: [adr, decision, security, daemon, authentication, http, protocol]
related: [../core/security-model.md, ../agents/interaction-model.md, 0005-daemon-owned-agent-loop.md, 0006-chat-delegates-coding-tasks.md]
glossary: [Client Token]
priority: required
reading_order: 9
---

# ADR-0009: Authenticated Daemon Clients

Status: **Current — accepted decision** as of 2026-09-24.

**Date:** 2026-09-24

## Context

`kotelid` listens on loopback TCP and HTTP. Anything that reaches either can
submit tasks, whose validation runs model-written code, and start agent turns
with write and shell tools. Loopback admits every local process and every
local user, so on a shared machine another user could drive the daemon as its
owner. The HTTP API already refuses other browser origins, but a local process
needs no browser.

## Decision

1. **A client token per daemon start.** At startup the daemon draws 32 bytes
   from the operating system's secure random source (`getrandom`) and writes
   them, hex-encoded, to `~/.koteli/auth/<tcp-port>.token`. On Unix the
   directory is 0700 and the file 0600; on Windows the file inherits the
   user profile's access list. The file is removed when the daemon stops,
   only if it still holds that daemon's token. It is never written to a
   project's `.koteli`, which may sit in a checkout other users can read.
2. **TCP connections authenticate first.** The first request on every
   connection must be `authenticate { token }`. Anything else, or a wrong
   token, is answered with `permission_denied` and the connection is closed;
   tokens are compared in constant time.
3. **Clients read the token by port.** `koteli-client` looks the token up
   from the daemon's TCP port for every socket it opens — requests,
   subscriptions, chat streams — so discovered and manual connections alike
   authenticate. `DaemonEndpoint.auth_token` can carry it explicitly; it is
   never serialized and its `Debug` output is redacted.
4. **HTTP uses a login link and a session cookie.** Every route needs the
   token as `Authorization: Bearer <token>` or the `koteli_session` cookie.
   `koteli dashboard` prints `http://127.0.0.1:<http-port>/?token=…`; opening
   it answers `303` to `/` with `Set-Cookie: koteli_session=…; HttpOnly;
   SameSite=Strict; Path=/`, after which the page's `fetch` and
   `EventSource` calls carry the cookie on their own. A bare `/` explains how
   to get a link. The origin guard still runs first.
5. **The endpoint names the HTTP port.** `daemon.json` gains `http_port` so
   `koteli dashboard` can build the link.

## Rationale

- **The filesystem is the trust boundary the user already has.** Whoever can
  read the user's home can already read their code and credentials; whoever
  cannot is now refused.
- **Per connection, not per request.** One check keeps the secret off every
  later frame and out of request logs.
- **A cookie keeps the token out of page scripts**, and `SameSite=Strict`
  keeps other sites' requests from carrying it.

## Consequences

- Clients from before this change cannot talk to the daemon; they receive a
  `permission_denied` naming the token file. A new client meeting an old
  daemon reports that the daemon does not support authentication.
- A dashboard session ends when the daemon restarts, since the token
  changes; the page says to run `koteli dashboard` again.
- Amended 2026-09-24: `GET /healthz` needs no token. It answers `200 ok` and
  nothing else, so supervisors and `kotelid --daemonize` can probe liveness;
  the origin guard still applies.
- Amended 2026-10-13: the session cookie is `koteli_session_<http-port>` and
  carries a secret drawn at each daemon start, not the token. Browsers scope
  cookies by host, not port: one shared name let a second daemon's login log
  the first out, and every local HTTP server the browser visits receives the
  cookie, which therefore must not open the TCP API. Bearer tokens and login
  links are unchanged. A cookie still reaches other local HTTP servers;
  keeping it from them needs header-based dashboard auth (**Future**).
- Processes of the daemon's own user remain trusted, as the
  [security model](../core/security-model.md) already assumes.
- A client sends the token to whatever listens on the port it named. If a
  daemon dies and another process takes its port, that process sees a token
  for a daemon that no longer exists.

## Alternatives considered

### 1. Filesystem-only sockets (Unix sockets, named pipes)

Access control by file permissions without a token, but Windows named pipes
and Unix sockets would each need their own transport, and HTTP would still
need a scheme.

### 2. HTTP off by default

A smaller surface, but the dashboard would need opting in; the link-and-cookie
scheme protects it without that step.

### 3. A token in every request envelope

Simpler framing, but the secret would ride on every frame and in any request
log.

## Verification

- `apps/kotelid/src/auth.rs` — token randomness and length, exact
  constant-time matching, redacted `Debug`, file contents and permissions,
  removal only of the daemon's own token.
- `apps/kotelid/src/handler.rs` — an unauthenticated or wrongly
  authenticated connection is refused and closed, and a correct one is
  served.
- `apps/kotelid/src/http.rs` — the session rules for bearer tokens, cookies,
  and login links; the full login flow against a served listener.
- `crates/protocol/src/auth.rs` — an endpoint never serializes or prints its
  token.
- `apps/cli/src/commands/dashboard.rs` — the link, and its failures without
  a dashboard port or a token.
- `apps/tui/tests/terminal_acceptance.rs` — the real TUI authenticates to a
  real daemon, including after a daemon restart.

## Related documents

- [Security model](../core/security-model.md)
- [Interaction model](../agents/interaction-model.md)
- [ADR-0005: Daemon-Owned Agent Loop](0005-daemon-owned-agent-loop.md)
- [ADR-0006: Chat Turns Delegate Coding Tasks](0006-chat-delegates-coding-tasks.md)
