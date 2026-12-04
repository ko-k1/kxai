# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P49: .agents/reference/runtime.md: under Driving the clients by hand, add: to test how a key is handled, drive koteli from a Python pty.fork() rendered with pyte (see live-check-delegation) and write the terminal bytes yourself, both the legacy form (Shift+Enter is CR, Ctrl+Backspace is 0x08) and the kitty form (CSI 13;2u), answering CSI ? u and CSI c to pick which terminal you are. Reason: tmux re-encodes keys and was missing, and the Shift+Enter bug showed only in the legacy bytes.
- P50: .agents/rules/clients.md: replace the Modifier::DIM thought rule with: fade a thought body by mixing each RGB foreground toward theme().muted (thought_style), which keeps its hue; use Modifier::DIM only for palette colours. Reason: WezTerm draws DIM as a thinner font, so DIM-only thoughts read as loud as the answer.
- P51: .agents/skills/debug-issue/SKILL.md: add to Gotchas: run cargo build -p koteli -p kotelid before a live check, because cargo test builds only test binaries and target/debug keeps the old executables. Reason: a live probe ran the old TUI and reported a working fix as absent.
<!-- pending:end -->
