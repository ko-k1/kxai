---
title: "ADR-0016: Remote Daemon Clients"
tags: [adr, decision, security, daemon, authentication, protocol, remote]
related: [0009-authenticated-daemon-clients.md, 0015-daemon-owned-conversations.md, ../core/security-model.md, ../agents/interaction-model.md]
glossary: [Client Token]
priority: required
reading_order: 16
---

# ADR-0016: Remote Daemon Clients

Status: **Partial — accepted decision; Decisions 1 (client tokens), 3
(remotes and `--daemon`), and 4 (the TLS listener with pinned certificates)
built; Decision 5 built (`by_client` is the token's name, shown by the TUI,
the GUI, and `koteli-cli`); the live check from a second host is not done**
as of 2026-11-24 (I-047 S1 to S5).
Amended 2026-11-24 by the user (I-047 S4): `max_clients` counts distinct
client tokens, each with as many connections as its client opens, not
connections; one `koteli-cli ask` opens two and a TUI several, so counting
connections refused a single client under a cap of 1.

**Date:** 2026-11-24

## Context

The user asked on 2026-11-20 for a "secure remote session", and
[ADR-0015](0015-daemon-owned-conversations.md) §9 left the daemon ready for
one: conversations live in the daemon, and clients send content, not paths.
Today `kotelid` listens on loopback only, and every client authenticates with
one secret per daemon start ([ADR-0009](0009-authenticated-daemon-clients.md)),
which cannot expire or be revoked for one client and changes at every
restart. Clients find a daemon only through local records. The evidence,
threat model, options, and acceptance per slice are in the
[remote sessions design](../core/security-model.md#remote-sessions-design).

## Decision

1. **Per-client tokens beside the per-start token.** `koteli-cli pair --name
   <label> [--expires <duration>]` (default 30 days, at most 365) issues a
   client token `kt1_<id>_<secret>` (32 random bytes) and prints it once.
   The daemon stores `~/.koteli/auth/clients.json` (0600, `schema_version: 1`)
   with each token's `id`, `label`, a `blake3` hash of the secret,
   `created_at`, `expires_at`, and `last_used_at`; never the secret.
   `authenticate { token }` keeps its shape and accepts a stored, unexpired
   client token compared in constant time. `koteli-cli clients` lists tokens;
   `koteli-cli clients revoke <label>` removes one and closes its live
   connections, and an expiring token's connections close too. The RPCs
   `client_token.issue`, `client_token.list`, and `client_token.revoke`
   answer only a loopback connection authenticated with the per-start token.
2. **Loopback is unchanged.** Loopback clients keep the per-start token file;
   ADR-0009 stands, and this decision extends it.
3. **Clients name a remote daemon.** `koteli-cli remote add|list|remove`
   keeps `~/.koteli/remotes.json` (0600, `schema_version: 1`) with each
   remote's name, `host:port`, token, and optional certificate fingerprint.
   `--daemon <name>` on `koteli-cli`, `koteli`, and `koteli-gui`, or
   `KOTELI_DAEMON`, connects to it instead of discovery. With `ssh -L` this
   is a remote session before any TLS listener exists.
4. **An opt-in TLS listener.** `[remote] listen = "<addr:port>"` and
   `max_clients` (default 8), read from the user's `~/.koteli/koteli.toml`
   only, never a project's `.koteli/`. Absent, nothing new binds. The
   listener serves the TCP JSON frames over TLS 1.3 (`tokio-rustls`),
   accepts only client tokens, and refuses an authenticated connection past
   `max_clients` with `permission_denied`. Its self-signed key is created on
   first start with the setting (`rcgen`), kept in
   `~/.koteli/auth/remote-key.pem` (0600); `pair` prints its SHA-256
   fingerprint, which the client pins.
5. **The token's label names the client.** A client token's connections use
   its label as `by_client` on `UserMessage` and `PromptResolved` instead of
   `client-<n>`, and every client shows it.
6. **Build order:** tokens, remote endpoint, TLS listener, labels, then a
   live check from a second network namespace or host.

## Rationale

- **Tokens first** serve every transport, so a tunnel works before the
  daemon grows a network listener.
- **Pinning at pairing** gives SSH-like trust without a certificate
  authority: the fingerprint travels with the token the user already copies.
- **Hashes only** keep a leaked `clients.json` from opening the daemon.
- **Only the per-start token administers tokens**, so a stolen client token
  cannot mint itself a longer life.

## Consequences

- New production dependencies: `tokio-rustls` and `rustls` directly (already
  in the lockfile through `reqwest`), and `rcgen`.
- Two new persisted files and new RPCs, commands, options, and config keys,
  all additive: older clients and daemons keep working on loopback.
- A client token is as powerful as its owner: per-client permissions and
  separate human identities are not part of this decision.
- The dashboard stays loopback only; HTTP is not served remotely.
- A turn a remote client started keeps running when its token is revoked or
  expires, as quitting does under ADR-0015.

## Alternatives considered

### 1. SSH tunnel only

No listener and no new dependency, but it needs SSH access to the daemon's
host. Kept as the path that works first (Decision 3), not the only one.

### 2. Tokens everywhere, loopback included

One authentication scheme, but it breaks every local client and replaces
ADR-0009's decision for no gain on a single-user machine.

### 3. A user-supplied key and certificate

No `rcgen`, but every user would make a certificate by hand before a first
remote session.

## Verification

Planned per build slice in the
[design's acceptance table](../core/security-model.md#recommended-shape-option-c).

## Related documents

- [ADR-0009: Authenticated Daemon Clients](0009-authenticated-daemon-clients.md)
- [ADR-0015: The Daemon Owns Conversations](0015-daemon-owned-conversations.md)
- [Security model](../core/security-model.md)
