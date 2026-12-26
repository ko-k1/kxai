# Runtime

Facts for running and observing the real system. The procedures that use them: [debug-issue](../skills/debug-issue/SKILL.md) and [verify-change](../skills/verify-change/SKILL.md).

## Ports and discovery

- `kotelid` listens on TCP `:42137` and loopback HTTP `:42138` by default; `--port` and `--http-port` override them (`8080` in examples is an override). Tests must not hardcode any of them.
- Each daemon writes its endpoint record to `~/.koteli/runtime/<project-hash>/daemon.json`, never into the project. Clients take the records whose project root holds their start directory (nearest first), then a `.koteli/daemon.json` an older daemon left, then `~/.koteli/daemon.json` (the newest daemon's), then `127.0.0.1:42137` — so outside any served project a client can still reach a daemon started for another checkout. The record carries the daemon's pid, version, and project root. Details: [local state](../../docs/operations/self-contained.md#local-state).
- Clients authenticate with a per-start token in `~/.koteli/auth/<tcp-port>.token` ([ADR-0009](../../docs/adr/0009-authenticated-daemon-clients.md)).

## Observe

```powershell
$env:RUST_LOG = 'debug'                                   # more log detail for processes started afterwards
cargo run -p koteli-cli -- status                         # tasks, events, uptime, provider readiness
cargo run -p koteli-cli -- agent list
cargo run -p koteli-cli -- --output json trace <task-id>  # a task's events as NDJSON; `log <task-id>` too
```

## Driving the clients by hand

- TUI: send keys with `tmux send-keys`, one key per call, about 150 ms apart. Text and Enter within 50 ms count as a paste, so Enter inserts a newline instead of sending.
- TUI key handling: drive `koteli` from a Python `pty.fork()` rendered with `pyte` (see [live-check-delegation](../skills/live-check-delegation/SKILL.md)) and write the terminal bytes yourself, both the legacy form (Shift+Enter is CR, Ctrl+Backspace is `0x08`) and the kitty form (`CSI 13;2u`), answering `CSI ? u` and `CSI c` to pick which terminal you are. Reason: tmux re-encodes keys and was missing, and the Shift+Enter bug showed only in the legacy bytes.
- GUI on Linux without the user's desktop: run a headless sway (`WLR_BACKENDS=headless`) and start the GUI through `nix develop` as an X11 client of that sway's Xwayland, then click with `xdotool` and capture with `grim`. `wlrctl` clicks and sway seat-cursor commands never reach a GPUI Wayland window there.
- Timings: compare `render_probe` runs by alternating saved base and feature test binaries; back-to-back batches per branch drift by more than the 10% budget.

## Logs

| Process | Where | Default level |
|---|---|---|
| `kotelid` | its console; with `--daemonize`, `~/.koteli/kotelid.log` | `info` |
| `koteli-cli` | its console | `info` |
| `koteli` (TUI) | `~/.koteli/session/tui.log` | `info,koteli=debug` |

`RUST_LOG` overrides each default.

## Traps

Read these before starting any real process by hand.

- A test `kotelid` writes `~/.koteli/daemon.json` and a record under `~/.koteli/runtime/` even on `--port` overrides, and clients outside its project then find it instead of the user's daemon: give it a scratch `HOME`, and stop it with SIGTERM so it removes both files.
- Run a TUI live check inside `unshare -rn`, with `ip link set lo up` there before starting a scratch `kotelid` on its default ports: discovery ends at 127.0.0.1:42137 whatever `HOME` says, so a TUI with a scratch `HOME` and no daemon of its own otherwise attaches to a daemon of the user listening there.
- Start a manual test `kotelid` and TUI from a launcher script with `HOME` set to a scratch dir whose `.koteli/agents.toml` names only a fake model. The daemon reads agent profiles only from `HOME/.koteli`, so a project `agents.toml` routes nothing and the user's real profiles would answer the turns; the scratch `HOME` also keeps the endpoint record out of the user's home.
- Daemon cleanup, such as cancelling a dropped turn's delegated task, runs asynchronously: before writing a live finding into `dev/gaps.md` or docs, confirm it in the test daemon's log and list the task states again a few seconds later.
- Stop a test process by the PID saved at launch (`$!`), never `pkill -f` with a pattern that also appears in the same command line: it matches the invoking shell and kills it.
- On Windows a running `kotelid` or `koteli` locks its `.exe`: stop it before `cargo build` and restart it after — otherwise the build fails or clients keep talking to the old binary.
- `RepoError::InterruptedTransaction` at startup means retained state under `.koteli/store/transactions/`; inspect it before anything else ([security model](../../docs/core/security-model.md)).
- Never delete `.koteli/` or `~/.koteli/` state to make an error go away — it is the evidence.
- An LM Studio model loaded at its default context (262k) can abort; load it explicitly with `POST <server>/api/v1/models/load {"model": <id>, "context_length": 65536}` (32768 for a ~20B model), unload with `/api/v1/models/unload {"instance_id": <id>}`, and read the state at `/api/v0/models` before a run.
