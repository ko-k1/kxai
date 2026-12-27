---
name: stop-cli-chat-turn
description: Stops a running `koteli-cli chat` turn on a slow stub model, in-process in a pty and with `--resume` against a scratch kotelid, and prints the screens and every request the model was sent. Use after changing how the CLI chat stops a turn, waits on a prompt, or follows a running turn, when the mock provider answers too fast to stop.
metadata:
  origin: agent
---

# Stop a CLI chat turn

Shows a stop where it happens: the stop line, whether the next request carries the stopped turn, the chat still open, and the terminal given back. Drawing the chat (banner, box, hint) is the `drive-cli-chat` skill; this needs a turn that is still running when a key arrives.

1. Build `koteli-cli` and `kotelid` and copy both into one directory of the job's tmp, so a parallel build cannot swap them mid-run.
2. Start the stub on a free port with its PID saved, `cd` to its directory as its own statement first: `nohup python3 -I assets/slow_model.py <port> <log> > stub.out 2>&1 & echo $! > stub.pid`. The last user message decides its first answer: `SLOW` streams one word a second, `RUN` asks to run `bash ls`, `RUNSLOW` runs `bash ls` and then streams slowly; the log lists each request's messages, so the next request shows what a stopped turn kept.
3. In-process: copy drive-cli-chat's `assets/pty_chat.py`, launch `chat --provider stub --base-url http://127.0.0.1:<port> --model stub --api-key stub-key --root .` (add `--yes` for `RUNSLOW` without its prompt), and replace its walk: send a prompt, wait about 4 s, send `\x03`, snapshot, then `go on`.
4. `--resume`: `python3 -I assets/resume_stop.py <bin dir> <new out dir> <port>` starts a scratch kotelid on two free ports with the stub as its model, waits for its endpoint record, starts `ask --yes "SLOW please"`, follows it from `chat --resume <id> --yes` in a pty, stops it, sends and stops `RUNSLOW please`, sends `go on`, and leaves with Ctrl+C at the prompt.
5. Verify: a turn stopped before any tool call completed shows `Stopped before a step was finished; say "go on" to continue.` and the next request carries it, followed by the note that it was stopped; one stopped after `bash` ran shows `What this turn changed is kept` and the next request carries the call and its result; no `error:` line follows a stop; the chat exits 0 with `ICANON`, `ECHO`, and `ISIG` back on; then stop the stub by its PID and check `pgrep -a kotelid` lists nothing of yours.

## Gotchas

- Wait for the scratch daemon's endpoint record before the first `koteli-cli` call: until it exists, discovery ends at 127.0.0.1:42137, where the user's own daemon may listen.
- A stop whose answer is read late can break the next request on the daemon's control connection ("response ID mismatch") while every unit test passes: only the `--resume` run against a real daemon shows it.
- The resumed chat prints `> ` without a newline; a snapshot taken before the next line shows whether it was flushed.
