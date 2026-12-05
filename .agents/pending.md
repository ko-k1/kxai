# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P55: .agents/reference/runtime.md Traps: add "Run a TUI live check inside `unshare -rn`, with `ip link set lo up` there before starting a scratch kotelid on its default ports: discovery ends at 127.0.0.1:42137 whatever HOME says, so a TUI with a scratch HOME and no daemon of its own otherwise attaches to a daemon of the user listening there. Reason: a scratch HOME hides the endpoint records, not the loopback default."
- P56: .agents/skills/live-check-delegation/SKILL.md Gotchas, the pty and pyte item: add "Read each row from `screen.buffer` and take an empty cell that does not follow a wide character as a space: `pyte.Screen.display` raises IndexError where a narrow character overwrote the left half of a wide one, which TUI screens with CJK text produce."
- P57: .agents/skills/verify-change/scripts/gate.py: before the first cargo step, measure free space where the target directory lives and, under about 20 GB, stop with the low-disk recipe (`cargo clean`, then CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0, with which the whole gate needs about 4 GB of target); also put that number in the host note of .agents/reference/commands.md. Reason: the host note went unread and a full disk failed Clippy midway, which reads like a compile error.
- P59: .agents/skills/improve-agents/scripts/loop.py: write each new journal entry to its own file under .agents/journal/, named so the files sort by time, and have load_journal read journal.md as history and then those files in name order; drop the union line from .gitattributes and the Merging note from .agents/README.md. Reason: GitHub ignores the union merge driver, so an open PR that journals conflicts on GitHub as soon as another PR that journals merges, and waits on a manual merge of origin/dev; separate files never collide.
- P61: plan-change: add a Gotchas section with "Before a plan claims an input is accepted (a target, path, or argument), follow it through every validator on its production path to where it is used, not only the first parser. Reason: a plan rested on run_coding_task normalizing `.` as the whole root while the daemon's validate_target refused it, which a linked test found only mid-slice."
<!-- pending:end -->
