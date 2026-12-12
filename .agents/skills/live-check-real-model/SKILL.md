---
name: live-check-real-model
description: Runs koteli end to end on a real model (LM Studio or Kilo) in a scratch home, one `koteli-cli ask` per scenario, and judges the result by hidden tests or by building and running what was made. Use when a change to delegation, orchestration, routing, or validation needs evidence on a real model, or when the user asks for a live or real-LLM test.
metadata:
  origin: agent
---

# Live-check on a real model

Produces, per scenario and model, PASS / PARTIAL / FAIL judged by the produced result, never by the task records agreeing. The scripted-stub check is [live-check-delegation](../live-check-delegation/SKILL.md).

1. Find a model: `curl <lm-studio>/api/v0/models` (the LM Studio host is the default of `live_base_url` in `apps/cli/tests/end_to_end/harness.rs` (`KOTELI_LIVE_BASE_URL` overrides it), not the `lm-studio` login in `~/.koteli/credentials.json`) and load one at 32k (`POST /api/v1/models/load {"model": <id>, "context_length": 32768}`); probe it once with one `write_file` tool, since a model that answers in prose makes no tool calls. For Kilo, check the model is still listed and free at `https://api.kilo.ai/api/gateway/models`; prefer the user's pick in `~/.koteli/runtime/model.json`.
2. Build `kotelid` and `koteli-cli`, then make one scratch `HOME` per provider with a `.gitconfig` of a generic identity, and log it in: `koteli-cli login lm-studio --base-url <url>/v1`, or pipe the user's Kilo key from `~/.koteli/credentials.json` into `login kilo --base-url https://api.kilo.ai/api/gateway --key -` so it never reaches a command line or log.
3. Per scenario make a fresh project directory under that home: for a change, a small git repo plus hidden tests kept outside it and proven to pass on a reference fix; for greenfield, an empty non-git directory and the user's own prompt.
4. Run from a launcher script started with `run_in_background`: `cd` to the project, start `kotelid --port <p> --http-port <p+1>` with no model flags and its PID saved, wait until `<scratch home>/.koteli/daemon.json` names port `<p>`, then for `koteli-cli status`, then `koteli-cli ask --yes --timeout 3600 --model <provider>/<model> "<prompt>"`, then save `task list`, `--output json task list`, and `task stats`, and stop the daemon by its PID.
5. Watch with a Monitor that polls `--output json task list` every 30 s and prints state changes; read the daemon log's `execution plan compiled` line for mode, steps, and `gateway=` (a real answer has hundreds of `gateway_tokens`).
6. Judge: copy the hidden tests in after the merge and run them, run `cargo clippy` and the binary; for greenfield, build and run every tool by hand under a throwaway `HOME`, interactive ones in a pty. A model that answers instead of delegating is a FAIL of that run, not of the harness.
7. Re-attach, when the slice asks a client detached mid-turn to follow the turn: `python3 -I assets/reattach.py <repo> <bin dir> <new out dir> [--provider kilo|lm-studio] [--scenario P25] [--kill-after 20]`. In its own scratch home and daemon it installs the scenario's package with `extension add`, SIGKILLs `ask --yes` mid-turn, and drives `chat --resume` in a pty until the turn's `done ·` line; check the session read `running` when killed, the turn ended, the chat exited 0, and termios came back.
8. Verify cleanup: `pgrep -a kotelid` shows only the user's daemon, `~/.koteli/daemon.json` kept its time, the scratch `credentials.json` holding a copied key is deleted, and the model you loaded is unloaded.

## Gotchas

- Export `RUSTUP_HOME` and `CARGO_HOME` set to your real ones in the launcher, before it sets `HOME`: the scratch `HOME` hides rustup's toolchains, so the turn's `run_checks` and every `cargo` command it runs fail with "no installed toolchains", and the model reports it could not verify.
- Wait for the scratch daemon endpoint record before the first `koteli-cli` call: until it exists, discovery ends at 127.0.0.1:42137, so a status poll from the scratch home reaches a daemon of the user listening there, which logs it as an unauthenticated client. Reason: a scratch HOME hides the endpoint records, not the loopback default.
- Never edit the launcher script while a run executes it: bash reads a script as it runs, so the run lost its place after `ask` and skipped its collection and the daemon stop.
- Give each rerun a new project directory name: the daemon keeps state per project path under the scratch home, so a reused path lists the earlier run's tasks.
- Everything after `ask --yes` is answered by policy: a worker's `ask_human` gets "decide yourself", so read the event log (`.koteli/runtime/<hash>/events/`) for what it asked.
- Free `/home` first if it is low: a rebuild after a protocol change needs several GB, and old worktrees' `target/` directories are the usual cause (ask before deleting).
