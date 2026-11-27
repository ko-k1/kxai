# I-059 S4a — idempotency keys (plan)

Status: done — agreed 2026-11-27; built and seen live (T-272). `peer.run_task` checks its key after verifying the request (scope: the sending node), not in the handler.

Builds the first part of item 6 of the [design](../../docs/mcp/architecture.md#peers-log-store-and-durable-inputs-design-i-059). S4 is split: S4a idempotency keys, S4b steering messages that survive a restart, S4c `check_change` without waiting.

## Behavior

1. A request envelope may carry `idempotency_key` (optional; 1–128 characters of `[A-Za-z0-9._:-]`; others are refused as invalid input). For `chat.agent.start`, `conversation.send`, and `peer.run_task`, the daemon answers a key it has seen from the same credential (client token label, or the per-start token) and method with the first request's response, without running it again:
   - while the first request still runs, the repeat waits for its answer;
   - once answered, the response is kept for 24 hours, the newest 2,000, in `~/.koteli/runtime/<project>/idempotency.jsonl` (0600, appended; compacted at start), so a repeat after a daemon restart is answered too;
   - a failed first request is not kept: a repeat runs again.
   Other methods ignore the key.
2. `peer.delegate` sends a fresh key with its `peer.run_task` (and a fresh signature) and, when the connection drops before an answer, reconnects and resends once with the same key.
3. `koteli-cli peer run … --idempotency-key <key>` sets the key, so a script's resend runs once.

## Files

`crates/protocol/src/envelope.rs`; `crates/infrastructure/src/{idempotency_store.rs, lib.rs}`; `crates/application/src/{idempotency.rs, lib.rs, peers.rs, daemon/{application,bootstrap}.rs}`; `apps/kotelid/src/handler{.rs,/dispatch.rs}`; `crates/client/src/client.rs`; `crates/protocol/src/peer.rs` (`PeerDelegateParams.idempotency_key`); `apps/cli/src/commands/peer.rs`; docs (MCP architecture, interaction model, self-contained), `CHANGELOG.md`, trackers.

Persisted: `idempotency.jsonl` (accepted in S1). Wire: an optional envelope field; an optional `PeerDelegateParams` field; a CLI option.

## Tests (each seen failing first)

Envelope round trip with and without the key, and an old envelope without it; key validation; the store: a hit, a miss for another credential or method, expiry, the 2,000 bound, reload after restart, a failed response not kept; concurrent repeats run once; the CLI option. **Live**: two daemons with the stub: `peer run b --idempotency-key k1 …` twice → one task on B, the same report twice; B restarted, a third time → the same report, still one task; a different key → a new task.
