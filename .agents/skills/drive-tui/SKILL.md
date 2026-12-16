---
name: drive-tui
description: Drives the koteli TUI in a real Linux pty against a scratch kotelid and prints its screens and, frame by frame, the colours of chosen cells. Use after changing what the TUI draws or animates (bars, highlights, fades, shimmers) when view tests cannot show what the real frame loop does.
metadata:
  origin: agent
---

# Drive the TUI in a pty

Shows what the `koteli` TUI draws on a real terminal and how its colours move over real frames, with nothing of the user's daemon, home, or clipboard touched; a turn needs a stub model (see Gotchas). The CLI chat has [drive-cli-chat](../drive-cli-chat/SKILL.md); the Windows ConPTY suite is [run-terminal-acceptance](../run-terminal-acceptance/SKILL.md).

1. Build both binaries and copy them out of the shared target dir: `cargo build -p kotelid -p koteli`, then copy `target/debug/kotelid` and `target/debug/koteli` into the job's tmp.
2. Copy `assets/pty_tui.py` to the job's tmp and edit its walk (between `try:` and `finally:`): `send(keys, wait)`, `snapshot(label, first=14)`, `timeline(label, keys, {name: (row, col, "fg"|"bg")})`, and `timeline_found(label, keys, rgb)`.
3. Run `python3 -I pty_tui.py <kotelid> <koteli> <scratch-dir> [kotelid args...]`, with absolute paths to both binaries (the daemon runs in `<scratch-dir>/home/workspace`) and a stub model's flags (see Gotchas) after `<scratch-dir>`. It starts the daemon on OS-assigned ports with `HOME` at `<scratch-dir>/home`, refuses to go on unless that daemon's endpoint record names its port, opens an 80x24 pty for the TUI, runs the walk, and stops both by PID.
4. Verify: each snapshot shows the expected rows; each timeline runs over the motion's intended length (frames about 16 ms apart at 60 fps) and ends on the settled colour; `daemon exit: 0` and `record left: False` close the output.

## Gotchas

- A scratch home has no model, so a turn only says `No model is set up`. To draw thoughts, tool calls, or a tool prompt, serve a streaming OpenAI-compatible stub, as live-check-delegation's `assets/stub_model.py` does, and start kotelid with `--llm-provider stub --llm-base-url http://127.0.0.1:<port> --llm-model stub --llm-api-key stub-key`. Reason: a turn-motion check found no turn to draw until a stub stood in.
- Sample an animation over real frames before calling it done: view and update tests call `poll_visible` directly and miss the frame loop's other callers. Reason: a maintenance tick calls `poll_visible` with `animate = false` every 100 ms, and motions that ended on that flag passed every test but played for one frame live.
- Probe colours as RGB the theme derives (`user_bg`, `search_current`): the default theme leaves `background` as `Reset`, which has no colour to compare or blend.
- A cell's text sits in the shared row with a gutter, scroll bar, and tab bar; find a probe cell in the final screen (`timeline_found`) rather than guessing its row, since row 0 can hold the tab's title.
