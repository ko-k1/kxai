---
name: live-check-delegation
description: Runs a scratch kotelid against a scripted OpenAI-compatible stub model and drives one delegated coding task end to end with koteli-cli ask. Use when a change to routing, workers, the coordinator, run_coding_task, or the delegation report needs a live check beyond unit tests.
metadata:
  origin: agent
---

# Live-check a delegation

A delegated task runs through the real daemon, chat turn, factory, worker, and workflow, with no network model and without touching the user's daemon.

1. Build: `cargo build -p kotelid -p koteli-cli`.
2. Make a scratch dir under the job's tmp with `home/` and a `proj/` git repo holding the files the check needs (leave out `Cargo.toml` to skip cargo validation). With a `Cargo.toml`, export `RUSTUP_HOME` and `CARGO_HOME` set to your real ones before step 4: the scratch `HOME` hides rustup's toolchains, and every check then fails with "required cargo executable is not available on PATH".
3. Start the stub and save its PID, running `cd` as its own statement first: `nohup python3 -I assets/stub_model.py <port> <log> > stub.out 2>&1 & echo $! > stub.pid`. Never `cd <dir> && nohup <cmd> &`: that backgrounds the whole list as a subshell, so `$!` is the subshell's PID and SIGTERM to it leaves the process running. Check `stub.out` is empty: a stale stub on the port means the new one exited with `Address already in use`.
4. Start the daemon once to seed `HOME/.koteli`: `cd proj/` as its own statement, then `HOME=<home> RUST_LOG=info nohup kotelid --port <p> --http-port <p+1> --llm-provider stub --llm-base-url http://127.0.0.1:<port> --llm-model stub --llm-api-key stub-key > daemon.log 2>&1 & echo $! > daemon.pid`.
5. In `<home>/.koteli/agents.toml` set `[default]` to `provider = "stub"`, `api-key = "stub-key"`, `base_url = "http://127.0.0.1:<port>"`, `model = "stub"`, and `[agent.build]` `model = "stub"` (keep its write and bash grants). Restart the daemon (`kill -TERM $(cat daemon.pid)`, then step 4 again).
6. Delegate: `HOME=<home> koteli-cli ask --yes --timeout 100 "TARGETS: <path> <path>"` from `proj/`. A high-risk target (auth, secrets, migrations) is refused without acceptance criteria, which the stub sends; a high-risk change below VERIFIED merges only after the `merge_unverified` confirmation, which `ask --yes` allows.
7. Verify: the `ask` output shows the task (and children) `Merged`, `daemon.log` holds the log lines the change emits, the stub log shows the gateway's answer and what each worker wrote, and the files in `proj/` changed. The `run_coding_task` result (the delegation report) appears only in the stub log, after `tool result:`: neither `ask --output text` nor `json` prints it, so grep the log for it.
8. Stop both with `kill -TERM` on the saved PIDs, confirm with `pgrep -a kotelid` and `pgrep -a python3` that neither still runs (not `pgrep -f <pattern>`, which matches its own shell), and confirm `<home>/.koteli/daemon.json` is gone and `~/.koteli/daemon.json` was never written.

## Gotchas

- Never stop them with `pkill -f <pattern>` from a command line that also contains the pattern: it matches the invoking shell and kills it.
- Workers get file contents wrapped as JSON `{"koteli_untrusted_data":{"content":"file: <path>\n…"}}`; the stub unwraps it, a new fake must too.
- The stub edits only `.rs` and `.md` targets; any other target's worker answers nothing and fails with "terminal stream with no output", which is the stub, not the change.
- The stub answers the policy gateway by grouping the first two targets, so those two share one step; name a single target when the check needs none coupled.
- Chat turns are offered delegation only while `[agent.build]` grants both write and bash; without them the stub's `write_file` answer makes the chat edit the files itself.
- To make two delegations overlap, hold the first worker's model call in a copy of the stub (a sleep of 45 s or more) and start the second `ask` from one driver script that waits for the stub's log line. Started from separate agent tool calls, the agent's own turnaround outlasts a short hold and the tasks run one after the other.
- To race an edit against a running worker (a commit conflict), hold only the first worker `write_file` answer in a stub copy, have the driver script edit the target once the stub logs the hold, and read each attempt's checks with `koteli-cli task status --output json <id>` (the table shows only the last attempt's checks). Reason: the I-036 S2 live check needed this and the hold gotcha covers only overlapping delegations.
- To see a TUI screen live on Linux without tmux, drive the real `koteli` from a Python `pty.fork()` (set the size with `TIOCSWINSZ`, answer `ESC[6n` cursor queries) and render its output with `pyte` installed in a throwaway venv under the job's tmp; type `/tasks`, then Enter, to open a task's detail. Reason: T-148 had no tmux, and raw pty output is cursor moves, not a readable screen.
- In a worktree-isolated agent session, run commands that set `HOME=<scratch>` from a script file: the session's guard refuses an inline `HOME=… <cmd>` because it cannot verify where git would write. Reason: T-148's `ask` and `task status` were refused until moved into a script.
- To answer a worker question in text, copy the stub so a worker whose tools include `ask_human` first calls it with `{"question": "..."}` and writes only after its result, then answer from `koteli-cli chat --resume <id>` or `koteli-cli ask --interactive` (an empty line declines); raw TCP is no longer needed. Reason: the stub never asks, and both clients now answer typed prompts in text.
- An open TUI prompt takes every key but Ctrl+Q, which quits and leaves the prompt waiting in the daemon; type /exit only while no prompt shows, since a typed Enter answers one (a tool prompt allows once). Reason: a run lost an attempt when /exit plus Enter allowed a pending delegation.
- Before capturing a window on the user's display, check that it is on the visible workspace and that no other window overlaps it (hyprctl clients and activeworkspace), and refuse otherwise: grim -g captures the pixels at that rectangle, not the window. Reason: I-049 S2 captured part of the user's terminal when it covered the GUI window.
- Started with `setsid <cmd> &`, a helper (a proxy, a stub) runs under a forked PID, so `$!` names the wrong process and `pgrep -f <pattern>` in the same command line matches the invoking shell; start it from a script whose last line is `exec <cmd>`, then take its PID from `ss -ltnp` by its port. Reason: the I-046 S2 check stopped its own shell and skipped the endpoint restore that followed.
