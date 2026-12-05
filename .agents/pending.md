# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P55: .agents/reference/runtime.md Traps: add "Run a TUI live check inside `unshare -rn`, with `ip link set lo up` there before starting a scratch kotelid on its default ports: discovery ends at 127.0.0.1:42137 whatever HOME says, so a TUI with a scratch HOME and no daemon of its own otherwise attaches to a daemon of the user listening there. Reason: a scratch HOME hides the endpoint records, not the loopback default."
- P56: .agents/skills/live-check-delegation/SKILL.md Gotchas, the pty and pyte item: add "Read each row from `screen.buffer` and take an empty cell that does not follow a wide character as a space: `pyte.Screen.display` raises IndexError where a narrow character overwrote the left half of a wide one, which TUI screens with CJK text produce."
- P57: .agents/skills/verify-change/scripts/gate.py: before the first cargo step, measure free space where the target directory lives and, under about 20 GB, stop with the low-disk recipe (`cargo clean`, then CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0, with which the whole gate needs about 4 GB of target); also put that number in the host note of .agents/reference/commands.md. Reason: the host note went unread and a full disk failed Clippy midway, which reads like a compile error.
- P58: .agents/rules/rust.md Tests: add "A CLI test of a command that needs a daemon, run where none is, makes it fail before connecting (an unknown `--daemon` remote, a malformed id): discovery ends at 127.0.0.1:42137 whatever HOME says, so an isolated HOME alone still reaches a daemon the developer runs there. Reason: a smoke test with a scratch HOME was answered by the running daemon of the user."
<!-- pending:end -->
