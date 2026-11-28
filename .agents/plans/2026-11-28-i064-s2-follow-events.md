# I-064 S2 — `peer events --follow` (plan)

Status: done — agreed 2026-11-28; built and seen live (T-290).

## Behavior

`koteli-cli peer events <peer> [--cursor N] [--follow [--timeout SECS]]`: without `--follow` as now. With it, the command prints what the first read returns, then reads again from the last `next cursor` every 2 seconds and prints only new records, until interrupted or, with `--timeout`, that many seconds; the text form ends with the last cursor (`next cursor: N`) so a later run can continue; `--output json` prints one record per line (NDJSON) and no cursor line. A read that fails ends the command with its error (exit category as now). Polling only: no new RPC method, no server stream.

## Files

`apps/cli/src/commands/peer.rs`; docs (interaction model's CLI list, MCP architecture's peer reads), `CHANGELOG.md`, trackers. Closes I-064.

No config, persisted, or wire change.

## Tests (each seen failing first)

The follow loop over a scripted gateway: two pages printed once each, an empty poll prints nothing, the timeout ends it with the last cursor; JSON lines. **Live**: `peer events btls --follow --timeout 40` started while B runs A's held task prints the task's records as they arrive, and stops with `next cursor: N`.
