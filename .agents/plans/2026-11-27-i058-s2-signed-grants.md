# I-058 S2 — node identity and signed grants (plan)

Status: done — agreed 2026-11-27; built and seen live (T-267); tokens are hex, not base64.

Builds items 1 to 3 of the [design](../../docs/core/security-model.md#node-identity-signed-grants-and-firecracker-design-i-058).

## Behavior

1. **Node identity** (`koteli-infrastructure::node_identity`): at start the daemon loads or creates `~/.koteli/node.json` (`{format: 1, node_id, rank, created_at}`, `rank` from `[node] rank`, default 0) and `~/.koteli/node.key` (32 bytes from the OS's random source, mode 0600 on Unix, written through temp file and rename); a wrong-sized key or another format is refused at start with the reason. `daemon.status` and `koteli-cli status` show the node id and rank.
2. **Signed grants** (`koteli-core::authority::SignedGrant`): `{format, node, agent, task, grants (as their `read:`/`write:`/… names), issued_at, expires_at, mac}`, `mac` the keyed BLAKE3 of the canonical JSON of the rest. `verify(key, node, now)` refuses naming why: `mac does not match`, `issued by node-…`, `expired at …`; `allows(agent, task)` adds `issued for task-…`.
3. **Issued and checked**: when the factory prepares a worker's repository it issues the worker's grant (expiry: the task's deadline, else 24 h) and records it in a `GrantRegistry` by task; the worker's `CapabilityEnforcer` verifies it before each write and proposal (a refusal is a write denial with the reason, recorded for the audit trail).
4. **To sub-processes**: the validation pipeline (checks and `check_change`) sets `KOTELI_GRANT` (base64 JSON) for the task's commands from the registry, and replaces the token with `[REDACTED]` in their output.
5. **Checking a token**: `grant.verify { token }` → `{ valid, reason?, node, agent, task, grants, expires_at }`; `koteli-cli grant check <token>` (or `-` for stdin) prints it; exit 5 when not valid.

## Files

`crates/core/src/authority.rs`; `crates/infrastructure/src/{node_identity.rs, lib.rs, repository/capability.rs, validation.rs}`; `crates/application/src/{agent/repository_scope.rs, agent/factory.rs, daemon/{bootstrap,config,application}.rs}`; `crates/protocol/src/{grant.rs, method.rs, lib.rs, status}`; `apps/kotelid/src/handler/dispatch.rs`; `crates/client/src/client.rs`; `apps/cli/src/{commands/grant.rs, commands/mod.rs, lib.rs, help_snapshot.txt, status}`; docs (security model, configuration, interaction model, self-contained runtime files), `CHANGELOG.md`, trackers.

Persisted: `node.json`, `node.key` (accepted in S1). Wire: `grant.verify`, node fields in status (additive).

## Tests (each seen failing first)

Identity: created once, kept across loads, a bad key refused, 0600. Grants: a valid one verifies; a changed grant, another node, an expired one, and another task are each refused with their reason. Enforcer: a write with a valid grant passes, with a tampered one is denied. Validation: the env var is set for the task and its token never appears in output. Wire shapes; CLI text and exit code. **Live**: a project test writes `$KOTELI_GRANT` to a scratch file during a stub task's checks; `koteli-cli grant check "$(cat …)"` → valid, naming the task and its `write:` grants; with one character of the payload changed → `mac does not match`, exit 5; the check's own output in `task status` shows no token.
