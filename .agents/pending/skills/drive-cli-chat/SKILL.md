---
name: drive-cli-chat
description: Drives `koteli-cli chat` on the mock provider inside a real Linux pty and prints each screen, gray input-box cells marked, through a small VT model. Use after changing the CLI chat's banner, input box, key handling, or log level, when unit tests cannot show what the terminal draws.
metadata:
  origin: agent
---

# Drive the CLI chat in a pty

Shows what `koteli-cli chat` draws on a real terminal, and that it gives the terminal back (cooked mode, no colour left set) when the chat ends. The TUI's Windows ConPTY suite is [run-terminal-acceptance](../../../skills/run-terminal-acceptance/SKILL.md), not this.

1. Build and copy the binary out of the shared target dir: `cargo build -p koteli-cli`, then copy `target/debug/koteli-cli` into the job's tmp, so a parallel build cannot swap it mid-run.
2. Run `python3 -I assets/pty_chat.py <binary> <scratch-dir> [cols rows]`. It sets `HOME` and `USERPROFILE` to `<scratch-dir>/home` for the child, opens an 80x24 pty with the child as its controlling terminal, types a scripted walk (a slash command, Tab, a long CJK message, Enter, more turns down to the bottom of the screen, Up, Ctrl+C twice), and prints the screen after each step. `#` marks a row with gray cells; `░` is a blank gray cell.
3. Edit the walk at the end of the script for the behavior you changed; keep a snapshot before and after it.
4. Verify: each snapshot shows the expected rows, the exit code is 0, `termios after exit` shows `ICANON`, `ECHO`, and `ISIG` back on, and `SGR background left set` is `None`.

## Gotchas

- Rebuild the screen from the whole byte log at every snapshot, never read by read: a read can end inside an escape sequence or a UTF-8 character, and a chunked replay draws stale rows the real terminal never shows.
- Run anything that sets `HOME` from a script file: a worktree session's guard refuses an inline `HOME=… <cmd>`.
- The VT model does not reflow old lines when the pty narrows, like xterm; a resize on a reflowing terminal (kitty, WezTerm, GNOME) stays unverified by it.
