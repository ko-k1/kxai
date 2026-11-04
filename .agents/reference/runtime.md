# Runtime

Facts for running and observing the real system. The procedures that use them: [debug-issue](../skills/debug-issue/SKILL.md) and [verify-change](../skills/verify-change/SKILL.md).

## Ports and discovery

- `kotelid` listens on TCP `:42137` and loopback HTTP `:42138` by default; `--port` and `--http-port` override them (`8080` in examples is an override). Tests must not hardcode any of them.
- Clients look for an endpoint record at `.koteli/daemon.json` from the start directory up through its parents, then `~/.koteli/daemon.json`, then `127.0.0.1:42137` — so a client can reach a daemon started for another checkout. The record carries the daemon's pid, version, and project root. Details: [local state](../../docs/operations/self-contained.md#local-state).
- Clients authenticate with a per-start token in `~/.koteli/auth/<tcp-port>.token` ([ADR-0009](../../docs/adr/0009-authenticated-daemon-clients.md)).

## Observe

```powershell
$env:RUST_LOG = 'debug'                                   # more log detail for processes started afterwards
cargo run -p koteli-cli -- status                         # tasks, events, uptime, provider readiness
cargo run -p koteli-cli -- agent list
cargo run -p koteli-cli -- --output json trace <task-id>  # a task's events as NDJSON; `log <task-id>` too
```

## Logs

| Process | Where | Default level |
|---|---|---|
| `kotelid` | its console; with `--daemonize`, `~/.koteli/kotelid.log` | `info` |
| `koteli-cli` | its console | `info` |
| `koteli` (TUI) | `~/.koteli/session/tui.log` | `info,koteli=debug` |

`RUST_LOG` overrides each default.

## Traps

- On Windows a running `kotelid` or `koteli` locks its `.exe`: stop it before `cargo build` and restart it after — otherwise the build fails or clients keep talking to the old binary.
- `RepoError::InterruptedTransaction` at startup means retained state under `.koteli/store/transactions/`; inspect it before anything else ([security model](../../docs/core/security-model.md)).
- Never delete `.koteli/` or `~/.koteli/` state to make an error go away — it is the evidence.
